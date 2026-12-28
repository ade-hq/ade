//! A letter for an agent that stands idle on an account where another one has stopped at the limit.
//! Nobody is at the screen to be asked, so the letter waits, the agent stays as it is, and the
//! queue says for what. The letter goes in once.
use super::{by_agents::still_runs, *};

/// A minute of the queue lasts 600 ms here, and each question goes to the client.
const QUICK: &str = "recovery_retry_ms = 100\nreading_min_interval_ms = 1\n";

/// A letter in the queue of its agent.
struct Letter {
    task: Value,
    idle: Value,
    begun: usize,
}

impl Letter {
    async fn given(core: &Core, team: &mut Team, idle: Value) -> Self {
        let args = team.assignment(&idle, "For the idle agent").await;
        Self::sent(core, args, idle, &mut team.owner).await
    }

    async fn sent(core: &Core, args: Value, idle: Value, by: &mut Client) -> Self {
        let task = args["task_id"].clone();
        let begun = starts(core, 0).len();
        let given = dispatch(by, args).await;
        println!("ADE1108 a letter for an idle agent: {given}");
        assert!(
            ok(&given)["queued_dispatch"]["op_id"].is_string(),
            "{given}"
        );
        Self { task, idle, begun }
    }

    /// Its entry in the queue, once it `is` so.
    async fn entry(&self, owner: &mut Client, is: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        let seen = tokio::time::timeout(BOUND, async {
            loop {
                let task = task_detail(owner, &self.task).await;
                last = task["queued_dispatches"][0].clone();
                if last["state"] != "queued" || is(&last) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        let seen = seen.await;
        println!("ADE1108 the letter in the queue: {last}");
        assert!(seen.is_ok(), "the letter does not say why it waits: {last}");
        last
    }

    /// The letter waits for `reason` on the account, and the agent stays as it is.
    async fn waits(
        &self,
        (core, owner): (&Core, &mut Client),
        account: &Account,
        reason: &str,
    ) -> Value {
        let entry = self.entry(owner, |entry| entry["error"].is_object()).await;
        assert_eq!(entry["state"], "queued", "the letter is lost: {entry}");
        assert!(entry["reason"].is_null(), "{entry}");
        let details = entry["error"]["details"].clone();
        assert_eq!(details["account_id"], account.id, "{entry}");
        assert_eq!(details["reason"], reason, "{entry}");
        for offer in [OFFER, "confirm_full_limit"] {
            assert!(details[offer].is_null(), "nobody is asked here: {entry}");
        }
        began_nothing(core, self.begun, &entry);
        still_runs(core, &self.idle, &entry);
        details
    }

    /// The letter went in with the one start since it was given.
    async fn went_in(&self, core: &Core, owner: &mut Client, launch: &Launch) {
        assert!(
            launch.args.last().unwrap().contains(BRIEF),
            "started without the letter: {:?}",
            launch.args
        );
        let entry = self.entry(owner, |_| false).await;
        assert_eq!(entry["state"], "admitted", "{entry}");
        assert!(entry["error"].is_null(), "{entry}");
        let assignments = task_detail(owner, &self.task).await["assignments"].clone();
        let id = &entry["assignment_id"];
        let given = (assignments.as_array().unwrap().iter()).filter(|one| one["id"] == *id);
        assert_eq!(given.count(), 1, "{assignments}");
        assert_no_letter(core, &self.idle);
        // The queue is looked through twice a second.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let begun = starts(core, self.begun);
        assert_eq!(begun.len(), 1, "one letter, one start: {begun:?}");
    }
}

/// Codex says nothing, so the room is unknown. Its later answer lets the letter go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_for_an_idle_agent_waits_until_codex_shows_room() {
    let (mut scene, idle) =
        Scene::beside_an_idle_agent_with(Failure::NoNetwork, QUICK, false).await;
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let letter = Letter::given(&scene.core, &mut scene.team, idle).await;
    let owner = &mut scene.team.owner;
    let details = letter
        .waits((&scene.core, owner), &scene.account, "vendor_limit_unknown")
        .await;
    assert!(details["unaskable"].is_null(), "{details}");
    assert_eq!(scene.program.questions() - asked, 1);
    let at = now();
    after(at).await;
    answered(&scene.core, &scene.account, 20, Some(at + HOUR), now());
    let launch = scene
        .launches
        .recv_timeout(BOUND)
        .expect("the letter waits on");
    let owner = &mut scene.team.owner;
    letter.went_in(&scene.core, owner, &launch).await;
}

/// The core asks again by itself: after a minute, after five, and then after each fifteen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_letter_asks_again_after_one_five_and_fifteen_minutes() {
    let (mut scene, idle) =
        Scene::beside_an_idle_agent_with(Failure::NoNetwork, QUICK, false).await;
    scene.program.fail(&scene.account);
    let before = scene.program.questions();
    let _letter = Letter::given(&scene.core, &mut scene.team, idle).await;
    let mut asked = Vec::new();
    let bound = Instant::now() + Duration::from_secs(60);
    while asked.len() < 5 && Instant::now() < bound {
        if scene.program.questions() - before > asked.len() {
            asked.push(Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let pauses: Vec<_> = (asked.windows(2))
        .map(|two| (two[1] - two[0]).as_millis())
        .collect();
    println!("ADE1108 the pauses between the questions, in ms: {pauses:?}");
    // One minute, five, and then fifteen each time. The queue is looked through twice a second.
    let steps = [(500, 2900), (2900, 8900), (8900, 26900), (8900, 26900)];
    assert_eq!(pauses.len(), steps.len(), "{pauses:?}");
    for (pause, (least, most)) in pauses.iter().zip(steps) {
        assert!((least..most).contains(pause), "{pauses:?}");
    }
    assert!(scene.launches.try_recv().is_err());
}

/// Its own later question brings the room, and no reading by somebody else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_letter_goes_in_once_its_own_question_shows_room() {
    let (mut scene, idle) =
        Scene::beside_an_idle_agent_with(Failure::NoNetwork, QUICK, false).await;
    scene.says(100);
    let letter = Letter::given(&scene.core, &mut scene.team, idle).await;
    let owner = &mut scene.team.owner;
    let details = letter
        .waits((&scene.core, owner), &scene.account, "vendor_limit_reached")
        .await;
    assert!(details["resets_at"].is_string(), "{details}");
    scene.says(20);
    let launch = scene
        .launches
        .recv_timeout(BOUND)
        .expect("the letter waits on");
    let owner = &mut scene.team.owner;
    letter.went_in(&scene.core, owner, &launch).await;
}

/// The stop itself names its reset, and Codex says nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_letter_names_the_reset_of_the_stop() {
    let (mut scene, idle) = Scene::beside_an_idle_agent(Failure::NoNetwork).await;
    let reset = (now() / 1000 + 7200) * 1000;
    scene.names_the_reset(reset);
    scene.program.fail(&scene.account);
    let letter = Letter::given(&scene.core, &mut scene.team, idle).await;
    let owner = &mut scene.team.owner;
    let details = letter
        .waits((&scene.core, owner), &scene.account, "vendor_limit_reached")
        .await;
    assert_eq!(details["resets_at"], timestamp(reset), "{details}");
}

/// An agent has given the letter. It is not lost to the target either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_of_an_agent_waits_as_a_persons_does() {
    let (mut scene, idle) =
        Scene::beside_an_idle_agent_with(Failure::NoNetwork, QUICK, false).await;
    scene.program.fail(&scene.account);
    let args = scene.team.assignment(&idle, "From the lead").await;
    let (mut lead, _) = scene.core.capability(&scene.team.lead_launch).await;
    let letter = Letter::sent(&scene.core, args, idle, &mut lead).await;
    let owner = &mut scene.team.owner;
    letter
        .waits((&scene.core, owner), &scene.account, "vendor_limit_unknown")
        .await;
    let at = now();
    after(at).await;
    answered(&scene.core, &scene.account, 20, Some(at + HOUR), now());
    let launch = scene
        .launches
        .recv_timeout(BOUND)
        .expect("the letter waits on");
    let owner = &mut scene.team.owner;
    letter.went_in(&scene.core, owner, &launch).await;
}

/// The person says yes to the question of their own press, and the letter goes in with that start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_yes_takes_the_waiting_letter_along() {
    let (mut scene, idle) = Scene::beside_an_idle_agent(Failure::NoNetwork).await;
    scene.program.fail(&scene.account);
    let letter = Letter::given(&scene.core, &mut scene.team, idle.clone()).await;
    let owner = &mut scene.team.owner;
    letter
        .waits((&scene.core, owner), &scene.account, "vendor_limit_unknown")
        .await;
    let (_, launch) = (scene.team)
        .resume_with_unknown_limit_confirmation(&idle, &scene.account, &scene.launches)
        .await;
    let owner = &mut scene.team.owner;
    letter.went_in(&scene.core, owner, &launch).await;
}

/// The agent's tab in the first event that shows it `is` so.
async fn tab_event(events: &mut Client, idle: &Value, is: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    let seen = tokio::time::timeout(BOUND, async {
        loop {
            let event = events.read().await;
            let tab = &event["data"]["terminal"];
            if event["name"] == "terminal.updated" && tab["id"] == idle["terminal"]["id"] {
                last = tab.clone();
                if is(tab) {
                    return;
                }
            }
        }
    });
    let seen = seen.await;
    println!("ADE1108 the tab of a letter: {}", last["waits"]);
    assert!(seen.is_ok(), "no such event of the tab: {last}");
    last
}

/// Nobody can ask such an account, as every Claude Code account on Windows, so the queue says that
/// the person has to start the agent. So does the agent's tab, until the letter is taken back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_says_that_nobody_can_ask_the_account() {
    let (core, mut team, account, _, idle, _peer) =
        by_agents::claude_with_an_idle_agent("unknown").await;
    let (mut events, _) = core.hello(core.owner_pid, None, FEATURES).await;
    let subscribed = json!({"topics":["terminals"]});
    ok(&events.req("events.subscribe", subscribed).await);
    let letter = Letter::given(&core, &mut team, idle).await;
    let details = letter
        .waits((&core, &mut team.owner), &account, "vendor_limit_unknown")
        .await;
    assert_eq!(details["unaskable"], true, "{details}");
    let entry = letter.entry(&mut team.owner, |_| true).await;
    let id = format!("limit_letter:{}", entry["op_id"].as_str().unwrap());
    let tab = tab_event(&mut events, &letter.idle, |tab| tab["waits"]["id"] == id).await;
    assert_eq!(tab["waits"]["reason"], "limit", "{tab}");
    // While it waits for something else, the same refusal beside it says nothing of a limit.
    let left = |reason: Option<&str>| {
        let handle = core.service().store_handle().unwrap();
        let store = handle.lock().unwrap();
        let op = entry["op_id"].as_str().unwrap();
        let changed = core.db().execute(
            "UPDATE task_dispatch_queue SET reason = ?1 WHERE op_id = ?2",
            params![reason, op],
        );
        assert_eq!(changed.unwrap(), 1);
        let terminal = &letter.idle["terminal"];
        let generation = terminal["generation"].as_u64().unwrap();
        let role = letter.idle["role"]["id"].as_str().unwrap();
        store.letter_left_to_a_person(role, generation).unwrap()
    };
    assert_eq!(left(Some("approval_pending")), None);
    assert!(left(None).is_some());
    let recall = json!({"queued_dispatch_id":entry["op_id"], "why":"No longer needed"});
    let recalled = team
        .owner
        .mutation("task.recall", recall, Uuid::now_v7())
        .await;
    assert_eq!(recalled["ok"], true, "{recalled}");
    tab_event(&mut events, &letter.idle, |tab| tab["waits"].is_null()).await;
}

/// Work past the plan may cost money there, and the person says yes to that. The letter that goes
/// along does not take their yes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_extra_charges_starts_the_agent_with_its_waiting_letter() {
    let (core, mut team, account, _, idle, _peer) =
        by_agents::claude_with_an_idle_agent("unknown").await;
    let letter = Letter::given(&core, &mut team, idle.clone()).await;
    let owner = &mut team.owner;
    letter
        .waits((&core, owner), &account, "vendor_limit_unknown")
        .await;
    let mut args = stop(&idle);
    args["session"] = json!("resume");
    let asked = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let offer = &asked["error"]["details"][OFFER];
    assert_eq!(offer["may_charge_extra"], true, "{asked}");
    began_nothing(&core, letter.begun, &asked);
    args[OFFER] = json!({"offer_id":offer["offer_id"], "confirm_extra_charge":true});
    args["expect_account_id"] = json!(account.id);
    let started = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    began_once(&core, letter.begun, &started);
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    letter.went_in(&core, owner, &launch).await;
}

/// The person starts the agent with words of their own, so the letter stays behind. It follows the
/// agent to its new generation and is given there once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_letter_follows_an_agent_that_began_without_it() {
    let (mut scene, idle) = Scene::beside_an_idle_agent_with(
        Failure::NoNetwork,
        "reading_min_interval_ms = 30000\n",
        true,
    )
    .await;
    scene.program.fail(&scene.account);
    let letter = Letter::given(&scene.core, &mut scene.team, idle.clone()).await;
    let owner = &mut scene.team.owner;
    letter
        .waits((&scene.core, owner), &scene.account, "vendor_limit_unknown")
        .await;
    let mut args = stop(&idle);
    args["session"] = json!("resume");
    args["prompt"] = json!("Look at this first");
    let refused = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let offer = scene.unknown_beside(&refused);
    let (op, args) = scene.yes(&("agent.relaunch", args), &offer);
    let owner = &mut scene.team.owner;
    let resumed = owner.mutation(op, args, Uuid::now_v7()).await;
    let role = ok(&resumed).clone();
    let launch = scene.launches.recv_timeout(BOUND).unwrap();
    assert!(!launch.args.last().unwrap().contains(BRIEF));
    let entry = letter.entry(owner, |_| false).await;
    assert_eq!(entry["state"], "admitted", "the letter is lost: {entry}");
    assert!(entry["error"].is_null(), "{entry}");
    assert_one_letter(&scene.core, &role);
    assert_eq!(starts(&scene.core, letter.begun).len(), 1);
}

/// An agent of the account has handed its task in and has got the next one from the lead. Its turn
/// goes on until this is over: then another agent of the account has stopped at the limit.
async fn beside_a_hand_in(consent: bool) -> (Scene, Letter) {
    let settings = if consent {
        "reading_min_interval_ms = 30000\n"
    } else {
        QUICK
    };
    let (core, program, launches, mut team) = Scene::ready_with(Failure::NoNetwork, settings).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    let project = team.project.clone();
    let role = start_codex(&mut team.owner, &project, &account, "second").await;
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, &role["terminal"], &launch, false).await;
    can_go_on(&core, &role).await;
    let args = team.assignment(&role, "Two rounds of work").await;
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let given = dispatch(&mut lead, args.clone()).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");
    let (mut hand, _) = core.capability(&launch).await;
    let hand_in = json!({"task_id":args["task_id"], "result":"ready", "summary":"Ready",
        "report":"Two rows"});
    ok(&hand.mutation("task.return", hand_in, Uuid::now_v7()).await);
    let mut scene = Scene::stopped(core, (program, launches), team, (account, worker, first)).await;
    scene.program.fail(&scene.account);
    if consent {
        let terms = json!({"account_id":scene.account.id, "overage":"possible"});
        ok(&scene.team.owner.req("account.update", terms).await);
        let consent = json!({"project_id":project, "account_id":scene.account.id, "allowed":true});
        ok(&scene.team.owner.req("control.overage.set", consent).await);
    }
    let letter = Letter::sent(&scene.core, args, role.clone(), &mut lead).await;
    let payload = json!({"type":"agent-turn-complete", "thread-id":launch.session,
        "turn-id":Uuid::now_v7()});
    let report = json!({"t":"ntf", "op":"adapter.report", "args":{
        "terminal_id":role["terminal"]["id"], "generation":role["terminal"]["generation"],
        "source":"codex_notify", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len()}});
    scene.team.owner.send(&report).await;
    (scene, letter)
}

/// The agent has stopped after its hand-in, as it should, and the next task waits for room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_after_a_hand_in_waits_until_codex_shows_room() {
    let (mut scene, letter) = beside_a_hand_in(false).await;
    let owner = &mut scene.team.owner;
    let entry = letter
        .entry(owner, |entry| entry["error"].is_object())
        .await;
    assert_eq!(entry["state"], "queued", "started on old room: {entry}");
    let details = &entry["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{entry}");
    assert_eq!(details["account_id"], scene.account.id, "{entry}");
    began_nothing(&scene.core, letter.begun, &entry);
    let at = now();
    after(at).await;
    answered(&scene.core, &scene.account, 20, Some(at + HOUR), now());
    let launch = scene
        .launches
        .recv_timeout(BOUND)
        .expect("the letter waits on");
    assert!(launch.args.last().unwrap().contains(BRIEF));
    let owner = &mut scene.team.owner;
    let entry = letter.entry(owner, |_| false).await;
    assert_eq!(entry["state"], "admitted", "{entry}");
    // The queue is looked through twice a second.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(starts(&scene.core, letter.begun).len(), 1);
}

/// The person has allowed paid work after the limit there, so the lead's next task starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_to_paid_work_lets_a_letter_after_a_hand_in_go() {
    let (mut scene, letter) = beside_a_hand_in(true).await;
    let owner = &mut scene.team.owner;
    let settled =
        |entry: &Value| entry["error"].is_object() || entry["reason"] == "approval_pending";
    let entry = letter.entry(owner, settled).await;
    // The project's approval of paid work is another matter.
    assert!(
        entry["state"] == "admitted" || entry["reason"] == "approval_pending",
        "the limit still holds it: {entry}"
    );
}
