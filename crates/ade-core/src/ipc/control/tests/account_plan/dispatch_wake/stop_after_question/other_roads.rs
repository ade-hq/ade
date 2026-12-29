//! The other ways of a person to put work on the account whose room was asked for before the stop.
//! A press can go on after an answer with room. Without it, the existing agent stays put.
use super::super::super::standing::{Vendor, with_pair};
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
    /// A Codex session on another account explicitly named by the person.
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
        args.as_object_mut().unwrap().remove("cwd");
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
    ClaudeSession::refuses(false).await;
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
    for way in [Way::Past, Way::SessionByPlan] {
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
    for way in [Way::Past, Way::Move, Way::Handover] {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_codex_session_cannot_move_to_another_account() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let (guest, (op, args)) = Way::Session.press(&mut scene).await;
    let guest = guest.unwrap();
    let terminal = &guest.role["terminal"];
    let binding = adapter(&scene.core, terminal).unwrap()["binding"].clone();
    let moves = move_states(&scene.core, terminal);
    let history = guest.account.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        guest.launch.session
    ));
    let saved = fs::read(&history).unwrap();
    let before = starts(&scene.core, 0).len();
    let asked = scene.program.questions();

    let answer = scene.team.owner.mutation(op, args, Uuid::now_v7()).await;
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["code"], "move_not_supported", "{answer}");
    assert_eq!(
        answer["error"]["details"]["reason"], "client_not_yet",
        "{answer}"
    );
    assert_eq!(answer["error"]["admitted"], false, "{answer}");
    began_nothing(&scene.core, before, &answer);
    scene.still_works(Some(&guest), &answer);
    assert_eq!(adapter(&scene.core, terminal).unwrap()["binding"], binding);
    assert_eq!(move_states(&scene.core, terminal), moves);
    assert_eq!(fs::read(history).unwrap(), saved);
    assert!(scene.launches.try_recv().is_err());
    assert_eq!(scene.program.questions(), asked);
}

/// A person explicitly names the Claude account to which adehq may copy the conversation.
struct ClaudeSession {
    core: Core,
    owner: Client,
    vendor: Arc<Vendor>,
    target: Account,
    source_account: Account,
    project: String,
    guest: Value,
    first: Launch,
    _guest_peer: Client,
    _target_peer: Client,
}

impl ClaudeSession {
    async fn new(named_reset: Option<i64>, fresh_room: bool) -> Self {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let (core, vendor, mut owner, pair) = with_pair(core).await;
        pack_git(&core, true);
        let expiry = now() + HOUR;
        vendor.says(20, expiry);
        let (guest, first) = core
            .launch(&mut owner, &pair.project, &pair.first.id, "guest", "worker")
            .await;
        let mut guest_peer = verified_claude(&core, &guest["terminal"], &first, false).await;
        idle(&core, &mut guest_peer, &guest["terminal"], &first).await;
        let (stopped, launch) = core
            .launch(
                &mut owner,
                &pair.project,
                &pair.second.id,
                "stopped",
                "worker",
            )
            .await;
        let terminal = &stopped["terminal"];
        let mut target_peer = verified_claude(&core, terminal, &launch, false).await;

        let before_stop = now();
        vendor.says_at(20, expiry, Some(before_stop));
        let service = core.service();
        let id = pair.second.id.clone();
        let read =
            tokio::task::spawn_blocking(move || service.read_limits_after_stop(&id, before_stop))
                .await
                .unwrap()
                .unwrap();
        assert!(
            read.reading
                .is_some_and(|reading| !reading.windows.is_empty())
        );
        after(now()).await;
        claude_stops(&core, &mut target_peer, terminal, &launch).await;
        if let Some(reset) = named_reset {
            let limit =
                json!({"kind":"usage_limit", "resets_at":timestamp(reset), "source":"forwarder"});
            under_lock(&core, || {
                let changed = core.db().execute(
                    "UPDATE generations SET launch = json_set(launch, '$.adapter.binding.limit', json(?2))
                     WHERE terminal_id = ?1 AND n = 1",
                    params![terminal["id"].as_str().unwrap(), limit.to_string()],
                );
                assert_eq!(changed.unwrap(), 1);
            });
        }
        if fresh_room {
            after(now()).await;
            vendor.says(20, expiry);
        }
        Self {
            core,
            owner,
            vendor,
            target: pair.second,
            source_account: pair.first,
            project: pair.project,
            guest,
            first,
            _guest_peer: guest_peer,
            _target_peer: target_peer,
        }
    }

    fn copy_press(&self) -> Value {
        let mut args = stop(&self.guest);
        args["session"] = json!("resume");
        // The owner's explicit choice of this account consents to copying this session there.
        args["account_id"] = json!(self.target.id);
        args
    }

    async fn refuses(named: bool) {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            return;
        }
        let reset = named.then(|| (now() / 1000 + 7200) * 1000);
        let mut scene = Self::new(reset, false).await;
        let before = starts(&scene.core, 0).len();
        let asked = scene.vendor.asked_of(&scene.target);
        let args = scene.copy_press();
        let answer = scene
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;

        assert_eq!(answer["ok"], false, "{answer}");
        assert_eq!(answer["error"]["admitted"], true, "{answer}");
        let details = &answer["error"]["details"];
        assert_eq!(details["account_id"], scene.target.id, "{answer}");
        if let Some(reset) = reset {
            assert_eq!(details["reason"], "vendor_limit_reached", "{answer}");
            assert_eq!(details["resets_at"], timestamp(reset), "{answer}");
        } else {
            assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
        }
        for offer in [OFFER, "confirm_full_limit"] {
            assert!(details[offer].is_null(), "{answer}");
        }
        assert_eq!(scene.vendor.asked_of(&scene.target) - asked, 1, "{answer}");
        began_nothing(&scene.core, before, &answer);
        assert_no_launch(&scene.core);
        assert!(
            terminal_generation(&scene.core, &scene.guest["terminal"], 1).is_some(),
            "{answer}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_claude_session_goes_on_once_the_stopped_account_shows_room() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let scene = ClaudeSession::new(None, true).await;
    let before = starts(&scene.core, 0).len();
    let asked = scene.vendor.asked_of(&scene.target);
    let args = scene.copy_press();
    let mut owner = scene.owner;
    let pressed =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = scene.core.launches.recv_timeout(2 * BOUND);
    if launch.is_err() && pressed.is_finished() {
        panic!(
            "the explicit copy was refused with room: {}",
            pressed.await.unwrap()
        );
    }
    let launch = launch.expect("the copied session starts with room");
    assert_resume(&launch, &scene.target, &scene.first);
    let mut terminal = scene.guest["terminal"].clone();
    terminal["generation"] = json!(2);
    let _peer = verified_claude(&scene.core, &terminal, &launch, true).await;
    let answer = tokio::time::timeout(BOUND, pressed).await.unwrap().unwrap();
    began_once(&scene.core, before, &answer);
    assert_eq!(scene.vendor.asked_of(&scene.target) - asked, 1, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_claude_session_refusal_names_the_target_reset() {
    ClaudeSession::refuses(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_past_shell_checks_room_after_another_agent_stops() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    scene.program.fail(&scene.account);
    let (_, args) = scene.past_session();
    let ask = scene.program.questions();
    let before = starts(&scene.core, 0).len();
    let shell = json!({
        "cwd":{"kind":"project","project_id":scene.team.project},
        "resume_past": args["resume_past"]
    });
    let answer = scene
        .team
        .owner
        .mutation("terminal.create", shell, Uuid::now_v7())
        .await;
    assert_eq!(
        answer["error"]["details"]["reason"], "vendor_limit_unknown",
        "{answer}"
    );
    assert_eq!(scene.program.questions() - ask, 1, "{answer}");
    began_nothing(&scene.core, before, &answer);
    assert_no_launch(&scene.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_requested_claude_plan_resume_skips_the_stopped_target_for_the_third_account() {
    plan_resume(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_shown_the_silent_account_must_confirm_the_third_before_launch() {
    plan_resume(true).await;
}

async fn plan_resume(shown: bool) {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let mut scene = ClaudeSession::new(None, false).await;
    let third = Account::register(
        &scene.core,
        &mut scene.owner,
        "third",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let reset = now() + HOUR;
    scene.source_account.reading(&scene.core, 100, reset);
    third.reading(&scene.core, 20, reset);
    plan(
        &scene.core,
        &scene.project,
        &[
            (&scene.source_account, None),
            (&scene.target, None),
            (&third, None),
        ],
        &[],
        false,
    );
    let org = Uuid::now_v7();
    claude_copy_organizations(&scene.first, &third, org, org);
    let asked = scene.vendor.asked_of(&scene.target);
    let before = starts(&scene.core, 0).len();
    let mut args = stop(&scene.guest);
    args["session"] = json!("resume");
    let mut owner = scene.owner;
    if shown {
        // A plain Continue respects the person's saved account even when the plan has room elsewhere.
        let held = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        assert_eq!(held["error"]["code"], "account_unusable", "{held}");
        let details = &held["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_reached", "{held}");
        assert_eq!(details["account_id"], scene.source_account.id, "{held}");
        assert_eq!(details["chosen_by"], "person", "{held}");
        began_nothing(&scene.core, before, &held);
        assert_no_launch(&scene.core);
    }
    // Continue now has no saved account and follows the plan.
    assert_eq!(
        scene
            .core
            .db()
            .execute(
                "DELETE FROM role_accounts WHERE role_id = ?1 AND chosen_by = 'person'",
                [scene.guest["role"]["id"].as_str().unwrap()],
            )
            .unwrap(),
        1
    );
    if shown {
        *scene.vendor.unanswered.lock().unwrap() = Some(scene.target.home.clone());
        args["expect_account_id"] = json!(scene.target.id);
        let refused = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        assert_eq!(refused["error"]["code"], "conflict", "{refused}");
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "account_changed", "{refused}");
        assert_eq!(details["expected_account_id"], scene.target.id, "{refused}");
        assert_eq!(details["account_id"], third.id, "{refused}");
        began_nothing(&scene.core, before, &refused);
        assert_no_launch(&scene.core);
        assert_eq!(scene.vendor.asked_of(&scene.target) - asked, 1, "{refused}");
        args["expect_account_id"] = json!(third.id);
        args["by_plan"] = json!(true);
    }
    let press =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = scene.core.launches.recv_timeout(2 * BOUND).unwrap();
    assert_resume(&launch, &third, &scene.first);
    let mut terminal = scene.guest["terminal"].clone();
    terminal["generation"] = json!(2);
    let _peer = verified_claude(&scene.core, &terminal, &launch, true).await;
    let answer = tokio::time::timeout(BOUND, press).await.unwrap().unwrap();
    began_once(&scene.core, before, &answer);
    assert_eq!(scene.vendor.asked_of(&scene.target) - asked, 1, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_default_cannot_authorize_a_copy_on_continue() {
    continue_across_organizations(false, false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_pick_cannot_authorize_a_copy_on_continue() {
    continue_across_organizations(true, false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plan_control_without_a_press() {
    continue_across_organizations(true, true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn original_plan_without_a_press() {
    continue_across_organizations(true, true, true).await;
}

fn removal_flag(core: &Core, terminal: &str) -> bool {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let store = handle.lock().unwrap();
    store
        .claude_generation(terminal, 1)
        .unwrap()
        .unwrap()
        .removed_from_plan
}

fn snapshot(core: &Core, terminal: &str, pass: &str) {
    let db = core.db();
    for (label, sql) in [
        (
            "gen1",
            "SELECT json_array(state, started_at, ended_at, end_reason, exit_status, forced, survivors) FROM generations WHERE terminal_id=?1 AND n=1",
        ),
        (
            "moves",
            "SELECT json_array(move_id, generation, trigger, state, outcome, json_extract(failure,'$.code'), created_at, finished_at) FROM account_moves WHERE terminal_id=?1 ORDER BY created_at",
        ),
    ] {
        let rows = db.prepare(sql).and_then(|mut stmt| {
            stmt.query_map([terminal], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        });
        eprintln!("ADE1133 {terminal} pass={pass} {label}={rows:?}");
    }
}

async fn continue_across_organizations(planned: bool, control: bool, original_plan: bool) {
    use crate::agents::claude::Transcript;

    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    pack_git(&core, true);
    vendor.says(20, now() + HOUR);
    // This project starts without a plan or a saved account.
    let project = core.project("continue");
    ok(&owner
        .req("account.set_default", json!({"account_id": pair.first.id}))
        .await);
    let guest = ok(&start(&mut owner, &project, "guest").await).clone();
    let first = last_launch(&core);
    assert_home(&first, &pair.first);
    let mut peer = verified_claude(&core, &guest["terminal"], &first, false).await;
    idle(&core, &mut peer, &guest["terminal"], &first).await;
    claude_copy_organizations(&first, &pair.second, Uuid::now_v7(), Uuid::now_v7());
    if original_plan {
        plan(&core, &project, &[(&pair.second, None)], &[], false);
    } else if planned {
        // Keep the running account in the plan while Continue picks the other one.
        plan(
            &core,
            &project,
            &[(&pair.second, None), (&pair.first, None)],
            &[],
            false,
        );
    } else {
        ok(&owner
            .req("account.set_default", json!({"account_id": pair.second.id}))
            .await);
    }
    let before = starts(&core, 0).len();
    let id = guest["terminal"]["id"].as_str().unwrap();
    let clock = std::time::Instant::now();
    let original = core.machine.identity_of(first.pid).unwrap();
    eprintln!(
        "ADE1133 begin terminal={id} planned={planned} control={control} old={original_plan} pid={} boot={} session={}",
        first.pid, original.boot, first.session
    );
    if original_plan {
        tokio::time::sleep(BOUND).await;
        let alive = core.machine.identity_of(first.pid);
        let removed = removal_flag(&core, id);
        snapshot(&core, id, "original");
        eprintln!(
            "ADE1133 {id} original_control alive={} removed_from_plan={removed}",
            alive.is_some()
        );
        if alive.is_none() {
            assert!(removed, "old plan lost generation 1 without removal");
        } else {
            assert_eq!(alive, Some(original.clone()));
        }
        assert_no_launch(&core);
        return;
    }
    if control {
        for pass in ["control1", "control2"] {
            tokio::time::sleep(BOUND).await;
            let alive = core.machine.identity_of(first.pid);
            eprintln!(
                "ADE1133 {id} pass={pass} ms={} alive={alive:?}",
                clock.elapsed().as_millis()
            );
            if alive.as_ref() != Some(&original) {
                snapshot(&core, id, pass);
                tokio::time::sleep(Duration::from_millis(500)).await;
                snapshot(&core, id, "control_later");
            }
            assert_eq!(alive, Some(original.clone()));
            assert_no_launch(&core);
        }
        let removed = removal_flag(&core, id);
        eprintln!("ADE1133 control completed {id} removed_from_plan={removed}");
        assert!(!removed);
        return;
    }
    let mut args = stop(&guest);
    args["session"] = json!("resume");
    for preview in [false, true] {
        eprintln!(
            "ADE1133 {id} preview={preview} press ms={}",
            clock.elapsed().as_millis()
        );
        let mut press = args.clone();
        if preview {
            press["expect_account_id"] = json!(pair.second.id);
            if planned {
                press["by_plan"] = json!(true);
            }
        }
        let refused = owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await;
        assert_eq!(refused["error"]["code"], "not_ready", "{refused}");
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "claude_copy_approval", "{refused}");
        assert_eq!(details["account_id"], pair.second.id, "{refused}");
        began_nothing(&core, before, &refused);
        assert_no_launch(&core);
        let alive = core.machine.identity_of(first.pid);
        eprintln!(
            "ADE1133 {id} preview={preview} refused ms={} alive={alive:?}",
            clock.elapsed().as_millis()
        );
        if alive.as_ref() != Some(&original) {
            snapshot(&core, id, if preview { "preview" } else { "plain" });
            tokio::time::sleep(Duration::from_millis(500)).await;
            snapshot(&core, id, "later");
        }
        assert_eq!(
            alive,
            Some(original.clone()),
            "terminal={id} preview={preview}"
        );
        assert!(
            Transcript::find(&pair.second.home, &first.session)
                .unwrap()
                .is_none()
        );
    }

    let removed = removal_flag(&core, id);
    eprintln!("ADE1133 {id} both refused, planned={planned} removed_from_plan={removed}");
    assert!(!removed);
    // In Replace agent the person sees the copy warning and selects this account.
    args["account_id"] = json!(pair.second.id);
    let press =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = core.launches.recv_timeout(2 * BOUND).unwrap();
    assert_resume(&launch, &pair.second, &first);
    let mut terminal = guest["terminal"].clone();
    terminal["generation"] = json!(2);
    let _peer = verified_claude(&core, &terminal, &launch, true).await;
    let answer = tokio::time::timeout(BOUND, press).await.unwrap().unwrap();
    began_once(&core, before, &answer);
    assert_no_launch(&core);
}
