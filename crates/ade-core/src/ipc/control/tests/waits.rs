//! What the owner is told about an agent in a raw terminal (docs/contracts/waiting.md).
use super::*;
use crate::{
    agents::waits,
    ipc::object,
    wire::{
        agents::{AdapterReportSource, AdapterState, ReportArgs},
        terminals::State,
    },
};

const PERMISSION: &str = "notifications.owner_permission";
const LIMIT: &str = "notifications.owner_limit";
const TURN_ENDED: &str = "notifications.turn_ended";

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

    /// The state the clients are shown, and whether the rule sees a wait in it.
    fn state(&self, core: &Core) -> (AdapterState, bool) {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let adapter = store.claude_generation(&self.terminal, 1).unwrap().unwrap();
        let tab = waits::Tab {
            id: &self.terminal,
            project: None,
            state: State::Running,
            generation: 1,
            binding: &adapter.binding,
            asked: waits::Asked::default(),
        };
        let wait = waits::read(&store, &tab, crate::supervisor::now()).unwrap();
        (adapter.binding.state, wait.is_some())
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
    wait_until_told(&core, PERMISSION, 1).await;
    assert_eq!(pm.state(&core), (AdapterState::WaitingApproval, true));
    pm.interrupted(&core, "permission_denied");
    assert_eq!(pm.state(&core), (AdapterState::WaitingInput, false));

    pm.types(&core, "How is it going?");
    pm.report(
        &core,
        "UserPromptSubmit",
        json!({"prompt": "How is it going?"}),
    );
    assert_eq!(pm.state(&core), (AdapterState::Running, false));
    pm.interrupted(&core, "stop");
    assert_eq!(pm.state(&core), (AdapterState::WaitingInput, false));
    assert_eq!(told(&core, TURN_ENDED), 0);
    assert_eq!(told(&core, PERMISSION), 1);
}
