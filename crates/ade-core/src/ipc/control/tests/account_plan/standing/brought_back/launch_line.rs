//! A moved dialogue's launch line and subsequent messages have separate payer checks.
use super::{
    changed_payer::{asked_who, later, some_looks},
    *,
};
use crate::{
    agents::{continuation, managed::queue_path},
    notifications::Language,
    pty::tests_hook::Gate,
    wire::agents::RecoveryCause,
};

const FIRST: &str = "Fix the build";
const NEXT: &str = "Then the tests";
const BRIEF: &str = "Read the project";

struct Unpark(Arc<Gate>);

impl Drop for Unpark {
    fn drop(&mut self) {
        self.0.open();
    }
}

fn texts(dialogue: &Dialogue) -> Vec<String> {
    dialogue
        .told
        .lock()
        .unwrap()
        .iter()
        .map(|frame| frame["message"]["content"].as_str().unwrap().to_owned())
        .collect()
}

async fn submits(owner: &mut Client, role: &Role, number: u8, text: &str) {
    let id = format!("8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e{number:02x}");
    let answer = owner
        .req(
            "dialogue.turn",
            json!({
                "terminal_id": role.terminal["id"],
                "expect_generation": role.terminal["generation"],
                "action": {"kind": "submit", "id": id, "text": text},
            }),
        )
        .await;
    ok(&answer);
}

async fn moved(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    dialogue: &Dialogue,
    at_target: impl FnOnce(),
) -> Role {
    let response = owner
        .mutation(
            "agent.start",
            json!({
                "project_id": pair.project, "client": "claude_code", "managed": true,
                "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
                "control": {"set": "worker"},
            }),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&response);
    let launch = dialogue.launch();
    assert_home(&launch, &pair.first);
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    let id = role.terminal["id"].as_str().unwrap().to_owned();
    let check = Unpark(core.service().pty.park_check_of(&id));
    let (refuse, refusals) = mpsc::channel();
    *dialogue.refusals.lock().unwrap() = Some(refusals);
    submits(owner, &role, 1, FIRST).await;
    is_told(dialogue, 1).await;
    submits(owner, &role, 2, NEXT).await;

    let prompt = json!({"prompt_id": "turn", "prompt": FIRST});
    role.reports("UserPromptSubmit", prompt).await;
    wait("the original turn", || {
        (role.state(core) == "running").then_some(())
    })
    .await;
    let resets_at = now() / 1_000 + 60 * 60;
    refuse
        .send(json!({
            "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets_at,
            "isUsingOverage": false,
            "unifiedWindows": {"five_hour": {"status": "rejected", "resetsAt": resets_at}},
        }))
        .unwrap();
    let stop = json!({"prompt_id": "turn", "error": "rate_limit"});
    role.reports("StopFailure", stop).await;
    wait("the source's stop at the limit", || {
        (adapter(core, &role.terminal)?["limit_stop"]["prompt"] == "turn").then_some(())
    })
    .await;
    *dialogue.refusals.lock().unwrap() = None;

    let launch = dialogue.launch();
    assert_resume(&launch, &pair.second, &role.launch);
    assert!(
        check.0.parks_within(BOUND),
        "the destination reached no verification"
    );
    at_target();
    let terminal = json!({"id": id, "generation": 2});
    let peer = verified_claude(core, &terminal, &launch, true).await;
    drop(check);
    wait("the move completed", || {
        (move_states(core, &role.terminal) == ["done"]).then_some(())
    })
    .await;
    Role {
        terminal,
        launch,
        peer,
        ..role
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moves_launch_line_goes_before_the_persons_message_while_the_client_is_silent() {
    let (core, vendor, mut owner, pair) = fixture().await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        true,
    );
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let _role = moved(&core, &mut owner, &pair, &dialogue, || {
        *vendor.method.lock().unwrap() = Some("silent");
        later(&core, 2 * MINUTE);
    })
    .await;
    is_told(&dialogue, 2).await;
    let line = continuation::line(RecoveryCause::Reset, Language::English);
    assert_eq!(
        texts(&dialogue).get(1),
        Some(&line),
        "the launch line goes first"
    );
    is_told(&dialogue, 3).await;
    assert_eq!(texts(&dialogue), [FIRST, line.as_str(), NEXT]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moves_launch_line_waits_if_another_payer_is_known() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        true,
    );
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = moved(&core, &mut owner, &pair, &dialogue, || {
        Names::Key.written(&core, &pair.second);
        later(&core, 2 * MINUTE);
    })
    .await;
    is_told(&dialogue, 2).await;
    let path = queue_path(
        core.service().platform.paths.as_ref(),
        role.terminal["id"].as_str().unwrap(),
        role.launch.session.parse().unwrap(),
    );
    let turns: Vec<Value> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let line = continuation::line(RecoveryCause::Reset, Language::English);
    assert_eq!(
        turns
            .iter()
            .filter(|turn| turn["text"] == line && turn["view"]["state"] == "queued")
            .count(),
        1,
        "the other payer must hold the launch line exactly once",
    );
    assert_eq!(texts(&dialogue), [FIRST, NEXT]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_to_a_moved_dialogue_still_asks_who_pays() {
    let (core, vendor, mut owner, pair) = fixture().await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        true,
    );
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let mut role = moved(&core, &mut owner, &pair, &dialogue, || {}).await;
    is_told(&dialogue, 3).await;
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id": "next", "prompt": NEXT}),
    )
    .await;
    role.reports("Stop", json!({"prompt_id": "next"})).await;
    wait("the moved dialogue stands", || {
        (role.state(&core) == "waiting_input").then_some(())
    })
    .await;
    let before = asked_who(&vendor);
    *vendor.method.lock().unwrap() = Some("silent");
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    wait("the payer question for the ordinary letter", || {
        (asked_who(&vendor) > before).then_some(())
    })
    .await;
    assert_eq!(
        texts(&dialogue).len(),
        3,
        "the letter went before the answer"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_launch_on_unknown_terms_still_asks_about_its_prompt() {
    let mut core = looks_often("");
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account =
        Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
    account.reading(&core, 20, now() + 60 * MINUTE);
    let (_, lead) = core
        .launch(&mut owner, &project, &account.id, "lead", "lead")
        .await;
    let (mut agent, _) = core.capability(&lead).await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    *vendor.method.lock().unwrap() = Some("silent");
    let args = json!({
        "project_id": project, "client": "claude_code", "managed": true,
        "role": {"key": "worker", "title": "worker"}, "cwd": {"kind": "project"},
        "account_id": account.id, "control": {"set": "worker"}, "prompt": BRIEF,
    });
    let op_id = Uuid::now_v7();
    let asked = agent.mutation("agent.start", args.clone(), op_id).await;
    assert_eq!(
        asked["error"]["details"]["reasons"],
        json!(["payer_unknown"]),
        "{asked}"
    );
    let approval = asked["error"]["details"]["approval_id"].clone();
    ok(&owner
        .req(
            "control.approval.decide",
            json!({
                "approval_id": approval, "decision": "approve",
            }),
        )
        .await);
    assert!(
        core.service().pty.silent_since(&account.id).is_none(),
        "the core knew of a silence before the approved launch"
    );
    later(&core, 2 * MINUTE);
    let approvals = owner
        .req("control.approval.list", json!({"project_id": project}))
        .await;
    let approved = ok(&approvals)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == approval)
        .expect("the original approval card");
    assert_eq!(approved["state"], "approved", "{approved}");
    agent.id += 1;
    agent
        .send(&json!({
            "t": "req", "id": agent.id, "op": "agent.start", "op_id": op_id,
            "approval": {"approval_id": approval}, "args": args,
        }))
        .await;
    let started = agent.read().await;
    let terminal = &ok(&started)["terminal"];
    let approvals = owner
        .req("control.approval.list", json!({"project_id": project}))
        .await;
    let used = ok(&approvals)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == approval)
        .expect("the original approval card");
    assert_eq!(used["state"], "used", "{used}");
    let launch = dialogue.launch();
    let _peer = verified_claude(&core, terminal, &launch, false).await;
    let started_waiting = Instant::now();
    let mut traced_wait = false;
    wait("the payer question for the approved launch prompt", || {
        if !traced_wait && started_waiting.elapsed() >= BOUND - Duration::from_secs(2) {
            traced_wait = true;
            let path = queue_path(
                core.service().platform.paths.as_ref(),
                terminal["id"].as_str().unwrap(),
                launch.session.parse().unwrap(),
            );
            let turns: Vec<Value> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            let prompt = turns.iter().find(|turn| turn["text"] == BRIEF);
            let state = adapter(&core, terminal)
                .and_then(|view| view["binding"]["state"].as_str().map(str::to_owned));
            println!(
                "ADE-1066 D: told={}, adapter={state:?}, prompt={}, reads={}, auth={}, unanswered={}, late={}, unpaid={}",
                dialogue.told(),
                prompt.map_or(&Value::Null, |turn| &turn["view"]["state"]),
                vendor.asked_of(&account),
                asked_who(&vendor),
                traced(&core, "changed_payer.unanswered"),
                traced(&core, "changed_payer.late_answer"),
                traced(&core, "changed_payer.unpaid"),
            );
            for stage in [
                "read_keeps_or_failed",
                "word",
                "known_payer",
                "no_seat",
                "read_error",
                "keeps",
                "no_plan_answer",
                "plan_answer",
                "wants_answer",
            ] {
                let count = core.trace.0.lock().unwrap().iter().filter(|event| {
                    matches!(event.stage, Stage::Core(name) if name.strip_prefix("test.1066.") == Some(stage))
                }).count();
                println!("ADE-1066 D: {stage}={count}");
            }
        }
        core.service().pty.silent_since(&account.id)
    })
    .await;
    some_looks().await;
    assert!(
        texts(&dialogue).is_empty(),
        "the prompt went before the answer"
    );

    vendor.says(20, now() + 60 * MINUTE);
    *vendor.method.lock().unwrap() = Some("claude.ai");
    later(&core, 2 * MINUTE);
    is_told(&dialogue, 1).await;
    some_looks().await;
    assert_eq!(texts(&dialogue), [BRIEF]);
}
