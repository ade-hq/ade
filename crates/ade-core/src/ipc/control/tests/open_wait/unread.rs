//! The wait `unread` (docs/contracts/waiting.md 2) of a role that hears its mail by its own open
//! wait, and of a dialogue, which the core wakes.
use super::*;

/// What the tab waits with, for a window that knows the reason.
async fn waits(core: &Core, lead: &Agent) -> Value {
    let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    lead.shown(&mut window).await["waits"]["reason"].clone()
}

async fn waits_at(core: &Core, lead: &Agent, at: i64) -> Value {
    let service = core.service();
    service.pty.test_look_for_wait(&service, &lead.terminal, at);
    waits(core, lead).await
}

/// Event: a lead ends its turn without its wait, and its worker's letter wakes nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_with_an_open_wait_never_waits_for_a_letter_and_a_deaf_one_does() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let mut wait = lead.hears(&core).await;
    let later = now() + SILENCE;
    assert_eq!(waits_at(&core, &lead, later).await, Value::Null);
    // The wait takes the letter.
    lead.mail(&core, &team.project);
    assert_eq!(ok(&wait.read().await)["state"], "met");
    assert_eq!(waits(&core, &lead).await, Value::Null);
    drop(wait);
    until("the end of the wait", || !lead.listed(&core)).await;
    // It ends the turn without a new one.
    lead.begins(&core, NOTICE).await;
    assert_eq!(lead.stops(&core).await.as_deref(), Some(REQUEST));
    assert_eq!(lead.stops(&core).await, None);
    assert_eq!(lead.state(&core), AdapterState::WaitingInput);

    // Nothing takes the next one, and the role is deaf only after its minute of silence.
    lead.mail(&core, &team.project);
    assert_eq!(waits_at(&core, &lead, now()).await, Value::Null);
    let later = now() + SILENCE;
    assert_eq!(waits_at(&core, &lead, later).await, "unread");

    // Its question to the person comes first.
    let asks = json!({"tool_name": "AskUserQuestion"});
    lead.reports(&core, "PermissionRequest", asks).await;
    assert_eq!(waits_at(&core, &lead, later).await, "question");
}

/// Event: a dialogue does not take the core's turn for its mail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_has_a_minute_to_be_woken_before_its_letter_waits_for_the_person() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let lead = Agent::start(&core, &mut owner, &team, "lead").await;
    {
        let shared = core.service().store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut adapter = store.claude_generation(&lead.terminal, 1).unwrap().unwrap();
        adapter.binding.notes.push(AdapterNote::ManagedDialogue);
        store.save_claude(&lead.terminal, &adapter).unwrap();
    }
    let before = now();
    lead.mail(&core, &team.project);
    assert_eq!(waits_at(&core, &lead, before + 59_999).await, Value::Null);
    let later = now() + SILENCE;
    assert_eq!(waits_at(&core, &lead, later).await, "unread");
}

/// The single agent of a project has no team that writes to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_set_agent_does_not_wait_for_a_letter() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let single = Agent::start(&core, &mut owner, &team, "agent").await;
    single.mail(&core, &team.project);
    let later = now() + SILENCE;
    assert_eq!(waits_at(&core, &single, later).await, Value::Null);
}

mod delivery;
