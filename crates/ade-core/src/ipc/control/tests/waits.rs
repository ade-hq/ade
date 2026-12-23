//! What the owner is told about an agent in a raw terminal (docs/contracts/waiting.md).
use super::*;
use crate::{
    agents::waits,
    ipc::object,
    wire::{
        agents::{AdapterReportSource, AdapterState, ReportArgs},
        terminals::{State, WaitReason},
    },
};

const PERMISSION: &str = "notifications.owner_permission";
const QUESTION: &str = "notifications.owner_question";
const LIMIT: &str = "notifications.owner_limit";
const TURN_ENDED: &str = "notifications.turn_ended";
/// What Claude Code begins a turn with when a background command of the agent has ended.
const NOTICE: &str = "<task-notification>\n<status>completed</status>\n</task-notification>";

struct Agent {
    terminal: String,
    session: String,
}

impl Agent {
    async fn start(
        core: &Core,
        owner: &mut Client,
        project: &str,
        account: &str,
        key: &str,
    ) -> Self {
        let (tab, launch) = core.launch(owner, project, account, key, key).await;
        let agent = Self {
            terminal: tab["terminal"]["id"].as_str().unwrap().into(),
            session: launch.session,
        };
        agent.report(core, "SessionStart", json!({"source": "startup"}));
        agent
    }

    fn report(&self, core: &Core, event: &str, mut payload: Value) {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.session);
        let service = core.service();
        let report = ReportArgs {
            terminal_id: self.terminal.clone(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        };
        service.pty.adapter_report(&service, &report, None);
    }

    /// The status line with a used-up window that resets at `reset`, in seconds.
    fn status_line(&self, core: &Core, reset: i64) {
        let window = json!({"used_percentage": 100, "resets_at": reset});
        let payload = json!({"session_id": self.session, "rate_limits": {"five_hour": window}});
        let service = core.service();
        let report = ReportArgs {
            terminal_id: self.terminal.clone(),
            generation: 1,
            source: AdapterReportSource::ClaudeStatusline,
            event: None,
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        };
        service.pty.adapter_report(&service, &report, None);
    }

    /// One whole turn, begun by `message`.
    fn turn(&self, core: &Core, message: &str) {
        self.report(core, "UserPromptSubmit", json!({"prompt": message}));
        self.report(core, "Stop", json!({}));
    }

    /// Escape, or No on a request.
    fn interrupted(&self, core: &Core, reason: &str) {
        let payload = json!({"source": "user", "reason": reason, "via": "terminal"});
        self.report(core, "Interrupt", payload);
    }

    /// The state the clients are shown, and what the rule sees in it.
    fn state(&self, core: &Core) -> (AdapterState, Option<WaitReason>) {
        let service = core.service();
        let asked = service.pty.asked(&self.terminal, 1);
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let adapter = store.claude_generation(&self.terminal, 1).unwrap().unwrap();
        let tab = waits::Tab {
            id: &self.terminal,
            project: None,
            state: State::Running,
            generation: 1,
            binding: &adapter.binding,
            prompted: adapter.prompt_passed(),
            asked,
        };
        let wait = waits::read(&store, &tab, crate::supervisor::now()).unwrap();
        (adapter.binding.state, wait.map(|wait| wait.reason))
    }

    fn types(&self, core: &Core, line: &str) {
        core.service()
            .pty
            .test_type(&self.terminal, format!("{line}\r").as_bytes());
    }
}

fn told(core: &Core, stage: &'static str) -> usize {
    let trace = core.trace.0.lock().unwrap();
    trace
        .iter()
        .filter(|event| event.stage == Stage::Core(stage))
        .count()
}

async fn wait_until_told(core: &Core, stage: &'static str, count: usize) {
    tokio::time::timeout(BOUND, async {
        while told(core, stage) < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{stage} came {} times", told(core, stage)));
    assert_eq!(told(core, stage), count);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_tells_each_request_once_and_only_the_pms_answers_to_the_person() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let pm = Agent::start(&core, &mut owner, &project, &account, "pm").await;
    let worker = Agent::start(&core, &mut owner, &project, &account, "worker").await;

    pm.turn(&core, "Mail came while you waited");
    assert_eq!(told(&core, TURN_ENDED), 0);
    pm.types(&core, "How is it going?");
    pm.turn(&core, "How is it going?");
    assert_eq!(told(&core, TURN_ENDED), 1);
    pm.turn(&core, "A background command ended");
    worker.types(&core, "And you?");
    worker.turn(&core, "And you?");
    assert_eq!(told(&core, TURN_ENDED), 1);

    let request = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
    worker.report(&core, "PermissionRequest", request.clone());
    wait_until_told(&core, PERMISSION, 1).await;
    // Claude reports nothing after a denial, so the state stays for the next request.
    worker.types(&core, "3");
    worker.report(&core, "PermissionRequest", request);
    wait_until_told(&core, PERMISSION, 2).await;
    worker.report(&core, "PostToolUse", json!({}));
    assert_eq!(told(&core, PERMISSION), 2);
    assert_eq!(told(&core, TURN_ENDED), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_single_agent_tells_its_answer_and_a_limit_claude_does_not_leave_itself() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("solo");
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode {
            project: &project,
            mode: AdapterAgentMode::Single,
        }])
        .unwrap();
    let account = core.account(&mut owner).await;
    let agent = Agent::start(&core, &mut owner, &project, &account, "agent").await;

    agent.turn(&core, "A timer fired");
    assert_eq!(told(&core, TURN_ENDED), 0);
    agent.report(&core, "UserPromptSubmit", json!({"prompt": "Go on"}));
    agent.report(&core, "StopFailure", json!({"error": "rate_limit"}));
    assert_eq!(told(&core, LIMIT), 0);
    agent.report(
        &core,
        "Notification",
        json!({"notification_type": "idle_prompt"}),
    );
    wait_until_told(&core, LIMIT, 1).await;

    agent.types(&core, "Try again");
    agent.turn(&core, "Try again");
    assert_eq!(told(&core, TURN_ENDED), 1);
    assert_eq!(told(&core, LIMIT), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_request_waits_no_longer_and_an_interrupted_answer_is_not_told() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let pm = Agent::start(&core, &mut owner, &project, &account, "pm").await;

    let question = json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": []}});
    pm.report(&core, "PermissionRequest", question);
    wait_until_told(&core, QUESTION, 1).await;
    assert_eq!(
        pm.state(&core),
        (AdapterState::WaitingApproval, Some(WaitReason::Question))
    );
    pm.interrupted(&core, "permission_denied");
    assert_eq!(pm.state(&core), (AdapterState::WaitingInput, None));

    // The next request is no question, and Claude's own notification does not make it one.
    let request = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
    pm.report(&core, "PermissionRequest", request);
    let reminder = json!({"notification_type": "permission_prompt"});
    pm.report(&core, "Notification", reminder);
    wait_until_told(&core, PERMISSION, 1).await;
    let asks = (AdapterState::WaitingApproval, Some(WaitReason::Permission));
    assert_eq!(pm.state(&core), asks);
    pm.interrupted(&core, "permission_denied");
    pm.types(&core, "How is it going?");
    pm.report(
        &core,
        "UserPromptSubmit",
        json!({"prompt": "How is it going?"}),
    );
    assert_eq!(pm.state(&core), (AdapterState::Running, None));
    pm.interrupted(&core, "stop");
    assert_eq!(pm.state(&core), (AdapterState::WaitingInput, None));
    assert_eq!(told(&core, TURN_ENDED), 0);
    assert_eq!((told(&core, QUESTION), told(&core, PERMISSION)), (1, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_the_client_began_right_after_enter_is_not_the_persons() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let pm = Agent::start(&core, &mut owner, &project, &account, "pm").await;

    pm.types(&core, "How is it going?");
    pm.turn(&core, NOTICE);
    assert_eq!(told(&core, TURN_ENDED), 0);
    pm.turn(&core, "How is it going?");
    assert_eq!(told(&core, TURN_ENDED), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_with_the_persons_words_after_a_notice_is_theirs() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let pm = Agent::start(&core, &mut owner, &project, &account, "pm").await;

    pm.types(&core, "And the tests?");
    pm.turn(&core, &format!("{NOTICE}\n{NOTICE}\n"));
    assert_eq!(told(&core, TURN_ENDED), 0);
    pm.turn(&core, &format!("{NOTICE}\nAnd the tests?"));
    assert_eq!(told(&core, TURN_ENDED), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_during_the_persons_turn_leaves_it_theirs_and_after_a_cut_one_does_not() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let pm = Agent::start(&core, &mut owner, &project, &account, "pm").await;
    let begins = |line: &str| {
        pm.types(&core, line);
        pm.report(&core, "UserPromptSubmit", json!({"prompt": line}));
    };

    begins("How is it going?");
    pm.turn(&core, NOTICE);
    assert_eq!(told(&core, TURN_ENDED), 1);
    // Escape ends the person's turn without a `Stop`, so the next one is the client's.
    begins("And the tests?");
    pm.interrupted(&core, "stop");
    pm.turn(&core, NOTICE);
    assert_eq!(told(&core, TURN_ENDED), 1);
    // So does an error. No turn is told after one, so the adapter has to say it.
    begins("And the build?");
    pm.report(&core, "StopFailure", json!({"error": "server_error"}));
    pm.report(&core, "UserPromptSubmit", json!({"prompt": NOTICE}));
    let shared = core.service().store_handle().unwrap();
    let adapter = shared.lock().unwrap().claude_generation(&pm.terminal, 1);
    assert!(adapter.unwrap().unwrap().client_turn());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_after_a_failed_one_is_told_and_the_error_stays_until_it_begins() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let pm = Agent::start(&core, &mut owner, &project, &account, "pm").await;
    let error = || {
        let shared = core.service().store_handle().unwrap();
        let adapter = shared.lock().unwrap().claude_generation(&pm.terminal, 1);
        adapter.unwrap().unwrap().binding.last_error
    };
    let failed = Some("server_error".to_owned());

    pm.types(&core, "Fix the build");
    pm.report(
        &core,
        "UserPromptSubmit",
        json!({"prompt": "Fix the build"}),
    );
    pm.report(&core, "StopFailure", json!({"error": "server_error"}));
    assert_eq!(error(), failed);
    // A subagent still asks, and a notice that joins its request begins no turn.
    let request = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
    pm.report(&core, "PermissionRequest", request);
    pm.report(&core, "UserPromptSubmit", json!({"prompt": NOTICE}));
    assert_eq!(error(), failed);
    pm.report(&core, "Stop", json!({}));
    assert_eq!((error(), told(&core, TURN_ENDED)), (failed, 0));

    pm.types(&core, "Go on");
    pm.report(&core, "UserPromptSubmit", json!({"prompt": "Go on"}));
    assert_eq!(error(), None);
    pm.report(&core, "Stop", json!({}));
    assert_eq!(told(&core, TURN_ENDED), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_is_told_once_when_a_turn_the_client_began_fails_at_it_again() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("solo");
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode {
            project: &project,
            mode: AdapterAgentMode::Single,
        }])
        .unwrap();
    let account = core.account(&mut owner).await;
    let agent = Agent::start(&core, &mut owner, &project, &account, "agent").await;
    let hours = |hours: i64| Some(crate::supervisor::now() / 1000 + hours * 3600);
    let (first, second) = (hours(1), hours(2));

    // The prompt, the reset that the status line shows, and how often the limit is told by then.
    for (prompt, reset, times) in [
        ("Go on", None, 1),
        (NOTICE, None, 1),
        (NOTICE, first, 2),
        (NOTICE, first, 2),
        (NOTICE, second, 3),
        // The person's own turn at the same limit is told as before.
        ("Try again", second, 4),
    ] {
        agent.report(&core, "UserPromptSubmit", json!({"prompt": prompt}));
        agent.report(&core, "StopFailure", json!({"error": "rate_limit"}));
        if let Some(reset) = reset {
            agent.status_line(&core, reset);
        }
        let idle = json!({"notification_type": "idle_prompt"});
        agent.report(&core, "Notification", idle);
        wait_until_told(&core, LIMIT, times).await;
        // The tab is looked at once a second.
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert_eq!(told(&core, LIMIT), times, "{prompt} {reset:?}");
    }
}

/// Types and waits until the tab has it, at a time of its own.
async fn typed_into(core: &Core, agent: &Agent, data: &str) {
    let service = core.service();
    let last = || service.pty.test_prompt_last_write(&agent.terminal);
    let before = last();
    tokio::time::sleep(Duration::from_millis(5)).await;
    service.pty.test_type(&agent.terminal, data.as_bytes());
    tokio::time::timeout(BOUND, async {
        while last() == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the tab takes the input");
}

/// Why a reap would keep the agent's role, `None` when it would not.
async fn kept(core: &Core, owner: &mut Client, project: &str, agent: &Agent) -> Option<Value> {
    let role = {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let adapter = store.claude_generation(&agent.terminal, 1).unwrap();
        adapter.unwrap().binding.role_id
    };
    let args = json!({"project_id": project, "role_ids": [role], "dry_run": true});
    let response = owner.req("role.reap", args).await;
    let kept = ok(&response)["kept"].as_array().unwrap();
    kept.first().map(|kept| kept["reason"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_outlives_a_turn_that_the_client_began() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let worker = Agent::start(&core, &mut owner, &project, &account, "worker").await;
    let draft = Some(json!("draft_possible"));

    typed_into(&core, &worker, "Fix the build\r").await;
    worker.turn(&core, "Fix the build");
    // Not confirmed idle yet, but nothing unsent.
    let working = Some(json!("working"));
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, working);

    typed_into(&core, &worker, "And the ").await;
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, draft);
    worker.report(&core, "UserPromptSubmit", json!({"prompt": NOTICE}));
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, draft);
    worker.report(&core, "Stop", json!({}));
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, draft);
    worker.turn(&core, NOTICE);
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, draft);

    typed_into(&core, &worker, "tests\r").await;
    worker.turn(&core, "And the tests");
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, working);
    // Claude's idle report counts five seconds after the last input.
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    let idle = json!({"notification_type": "idle_prompt"});
    worker.report(&core, "Notification", idle);
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, None);
}

/// Restarts the agent's role with the wait, `None` once it has begun anew, else why not.
async fn restart_refused(
    core: &Core,
    owner: &mut Client,
    agent: &Agent,
    wait_ms: u32,
) -> Option<Value> {
    let role = {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let adapter = store.claude_generation(&agent.terminal, 1).unwrap();
        adapter.unwrap().binding.role_id
    };
    let args = json!({
        "role_id": role, "expect_generation": 1, "session": "new", "wait_ms": wait_ms,
    });
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    if response["ok"] == true {
        assert_eq!(response["result"]["terminal"]["generation"], 2);
        return None;
    }
    assert_eq!(response["error"]["code"], "not_idle", "{response}");
    Some(response["error"]["details"].clone())
}

/// A minute of silence: Claude's idle report counts five seconds after the last input.
async fn falls_silent(core: &Core, agent: &Agent) {
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    let idle = json!({"notification_type": "idle_prompt"});
    agent.report(core, "Notification", idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waited_restart_leaves_a_begun_line_and_goes_on_once_it_is_sent() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let worker = Agent::start(&core, &mut owner, &project, &account, "worker").await;

    typed_into(&core, &worker, "Fix the build\r").await;
    worker.turn(&core, "Fix the build");
    let working = Some(json!({}));
    assert_eq!(
        restart_refused(&core, &mut owner, &worker, 100).await,
        working
    );

    typed_into(&core, &worker, "And the ").await;
    worker.turn(&core, NOTICE);
    falls_silent(&core, &worker).await;
    let draft = Some(json!({"reason": "draft_possible"}));
    assert_eq!(
        restart_refused(&core, &mut owner, &worker, 100).await,
        draft
    );

    typed_into(&core, &worker, "tests\r").await;
    worker.turn(&core, "And the tests");
    falls_silent(&core, &worker).await;
    assert_eq!(
        restart_refused(&core, &mut owner, &worker, 2_000).await,
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_begun_during_the_persons_turn_is_a_draft_and_the_answer_to_a_request_is_not() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let worker = Agent::start(&core, &mut owner, &project, &account, "worker").await;
    let begins = async |line: &str| {
        typed_into(&core, &worker, &format!("{line}\r")).await;
        worker.report(&core, "UserPromptSubmit", json!({"prompt": line}));
    };
    let request = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});

    begins("Fix the build").await;
    worker.report(&core, "PermissionRequest", request.clone());
    typed_into(&core, &worker, "1").await;
    // The mouse on its way over the tab.
    typed_into(&core, &worker, "\x1b[<35;20;10M").await;
    worker.report(&core, "Stop", json!({}));
    falls_silent(&core, &worker).await;
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, None);

    begins("Now the tests").await;
    typed_into(&core, &worker, "And ").await;
    worker.report(&core, "PermissionRequest", request);
    typed_into(&core, &worker, "1").await;
    worker.report(&core, "Stop", json!({}));
    falls_silent(&core, &worker).await;
    let draft = Some(json!("draft_possible"));
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, draft);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answered_question_of_two_parts_leaves_no_draft_and_the_next_key_begins_one() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let worker = Agent::start(&core, &mut owner, &project, &account, "worker").await;
    let question = json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": []}});

    typed_into(&core, &worker, "Fix the build\r").await;
    worker.report(
        &core,
        "UserPromptSubmit",
        json!({"prompt": "Fix the build"}),
    );
    worker.report(&core, "PermissionRequest", question.clone());
    typed_into(&core, &worker, "1").await;
    typed_into(&core, &worker, "2").await;
    worker.report(&core, "PostToolUse", question.clone());
    worker.report(&core, "Stop", json!({}));
    falls_silent(&core, &worker).await;
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, None);

    typed_into(&core, &worker, "Now the tests\r").await;
    worker.report(
        &core,
        "UserPromptSubmit",
        json!({"prompt": "Now the tests"}),
    );
    worker.report(&core, "PermissionRequest", question.clone());
    typed_into(&core, &worker, "1").await;
    worker.report(&core, "PostToolUse", question);
    typed_into(&core, &worker, "And ").await;
    worker.report(&core, "Stop", json!({}));
    falls_silent(&core, &worker).await;
    let draft = Some(json!("draft_possible"));
    assert_eq!(kept(&core, &mut owner, &project, &worker).await, draft);
}
