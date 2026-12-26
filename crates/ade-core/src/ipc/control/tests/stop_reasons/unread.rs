//! A letter that lies unread beside a worker that has stopped (docs/contracts/waiting.md 5) hides
//! the stop from nobody.

use super::*;

/// Event: a worker ends its turn without handing in, as its lead's message arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_with_an_unread_letter_has_stopped_all_the_same() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let to = json!({"kind": "role", "role_id": worker.started["role"]["id"]});
    let letter = json!({"project_id": team.project, "to": to, "text": "Count the views, too"});
    lead.does("mail.send", letter).await;
    worker.stops(&core);
    let since = worker.since(&core);

    let service = core.service();
    let at = now() + 2 * MINUTE;
    let terminal = worker.terminal();
    assert!(service.pty.test_look_for_wait(&service, terminal, at));
    let asked = service.pty.asked(terminal, worker.generation());
    assert!(asked.unwoken.is_some(), "the person has its row");
    worker.looks(&core, at);
    let record = json!({"reason": "turn_ended", "evidence": "turn_report", "at": timestamp(at)});
    let what = "It ended its turn and did not hand in the task.";
    let notice = work.notice("worker", what, since, None, at);
    work.told_once(&core, &record, &notice);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unread_worker_mail_tells_the_dispatcher_once_after_five_minutes() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let letter = json!({
        "project_id": team.project,
        "to": {"kind": "role", "role_id": worker.started["role"]["id"]},
        "text": "Count the views, too"
    });
    lead.does("mail.send", letter).await;
    worker.stops(&core);
    let (at, wait) = looks_for_unread(&core, &team, &worker);
    assert!(owner_tab(&core, &worker).await["waits"].is_null());
    assert!(!tells_person(&core, &worker, &wait, at + 5 * MINUTE - 1));
    assert!(work.notices(&core, "unread").is_empty());

    assert!(!tells_person(&core, &worker, &wait, at + 5 * MINUTE));
    assert!(!tells_person(&core, &worker, &wait, at + 6 * MINUTE));
    let notices = work.notices(&core, "unread");
    assert_eq!(notices.len(), 1, "{notices:?}");
    let letter = notices[0].0["message_id"].as_str().unwrap();
    {
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let role = worker.started["role"]["id"].as_str().unwrap();
        assert!(
            crate::agents::waits::told_letters(&store, role, 0, true)
                .unwrap()
                .contains(letter)
        );
        assert!(
            crate::agents::waits::told_letters(&store, role, 0, false)
                .unwrap()
                .is_empty()
        );
    }
    assert!(
        lead.inbox()
            .await
            .iter()
            .any(|mail| mail["notice"]["event"] == "unread")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unread_free_reviewer_mail_goes_to_the_pm_with_no_task() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let pm = team.starts(&core, "pm", "pm").await;
    let mut reader = pm.leads(&core, &team).await;
    let reviewer = team.starts(&core, "reviewer", "reviewer").await;
    leave_letter(&mut team, &reviewer).await;
    reviewer.begins(&core, "Read the change");
    reviewer.stops(&core);
    let (at, wait) = looks_for_unread(&core, &team, &reviewer);
    assert!(owner_tab(&core, &reviewer).await["waits"].is_null());
    assert!(!tells_person(&core, &reviewer, &wait, at + 5 * MINUTE));
    assert!(!tells_person(&core, &reviewer, &wait, at + 6 * MINUTE));
    let unread: Vec<_> = reader
        .inbox()
        .await
        .into_iter()
        .filter(|mail| mail["notice"]["event"] == "unread")
        .collect();
    assert_eq!(unread.len(), 1, "{unread:?}");
    assert!(unread[0]["task_id"].is_null());
    assert!(unread[0]["notice"]["assignment_id"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unread_free_worker_mail_without_a_pm_waits_for_the_person() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = team.worker(&core, "worker").await;
    leave_letter(&mut team, &worker).await;
    worker.begins(&core, "Read the change");
    worker.stops(&core);
    let (at, wait) = looks_for_unread(&core, &team, &worker);
    assert_eq!(owner_tab(&core, &worker).await["waits"]["reason"], "unread");
    assert!(tells_person(&core, &worker, &wait, at + 5 * MINUTE));
    assert!(!tells_person(&core, &worker, &wait, at + 6 * MINUTE));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mode_notice_does_not_make_a_free_worker_wait_for_somebody() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = team.worker(&core, "worker").await;
    worker.begins(&core, "Count the rows");
    worker.stops(&core);
    let service = core.service();
    {
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        store
            .put_step_change(
                &team.project,
                worker.started["role"]["id"].as_str().unwrap(),
                None,
                &[],
                "The project now uses the careful mode.",
                now(),
            )
            .unwrap();
    }
    service.pty.test_look_for_wait(
        &service,
        worker.terminal(),
        worker.since(&core) + 2 * MINUTE,
    );
    let tab = owner_tab(&core, &worker).await;
    assert_eq!(tab["unread_mail_count"], 1, "{tab}");
    assert!(tab["waits"].is_null(), "{tab}");
    assert!(
        service
            .pty
            .asked(worker.terminal(), worker.generation())
            .unwoken
            .is_none()
    );
}

async fn owner_tab(core: &Core, agent: &Agent) -> Value {
    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain(["unread_wait", "unread_wait_routing"])
        .collect();
    let (mut window, welcome) = core.hello(core.owner_pid, None, &features).await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("unread_wait_routing"))
    );
    let list = window.req("terminal.list", json!({})).await;
    ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == agent.terminal())
        .unwrap()
        .clone()
}

async fn leave_letter(team: &mut Team, agent: &Agent) {
    let mail = team
        .owner
        .mutation(
            "mail.send",
            json!({
                "project_id": team.project,
                "to": {"kind": "role", "role_id": agent.started["role"]["id"]},
                "text": "Please read this"
            }),
            Uuid::now_v7(),
        )
        .await;
    ok(&mail);
}

fn looks_for_unread(
    core: &Core,
    team: &Team,
    agent: &Agent,
) -> (i64, crate::wire::terminals::Waits) {
    use crate::{
        agents::waits,
        wire::terminals::{State, WaitReason},
    };

    let at = agent.since(core) + 2 * MINUTE;
    let service = core.service();
    let terminal = agent.terminal();
    let generation = agent.generation();
    assert!(service.pty.test_look_for_wait(&service, terminal, at));
    let shared = service.store_handle().unwrap();
    let store = shared.lock().unwrap();
    let adapter = store
        .claude_generation(terminal, generation)
        .unwrap()
        .unwrap();
    let tab = waits::Tab {
        id: terminal,
        project: Some(&team.project),
        state: State::Running,
        generation,
        binding: &adapter.binding,
        prompted: adapter.prompt_passed(),
        asked: service.pty.asked(terminal, generation),
    };
    let wait = waits::read(&store, &tab, at).unwrap().unwrap();
    assert_eq!(wait.reason, WaitReason::Unread);
    (at, wait)
}

fn tells_person(core: &Core, agent: &Agent, wait: &crate::wire::terminals::Waits, at: i64) -> bool {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let mut store = shared.lock().unwrap();
    service.pty.tells_unread(
        &service,
        &mut store,
        agent.terminal(),
        agent.generation(),
        wait,
        at,
    )
}
