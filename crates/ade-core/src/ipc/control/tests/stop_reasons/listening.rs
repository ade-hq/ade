//! A worker keeps a wait for its mail open whether it works or not (docs/contracts/tasks.md 2.4
//! and 3.3), so that wait hides neither its stop nor that its work is over.

use super::*;
use crate::wire::{agents::AdapterVerification, tasks::TaskCiChecks};

/// What `ade event wait --ci` waits for, on a commit whose checks nobody can read here.
fn mail_and_checks(core: &Core, project: &str) -> Value {
    let shared = core.service().store_handle().unwrap();
    let mut store = shared.lock().unwrap();
    let mut policy = store.task_policy(project).unwrap().unwrap();
    policy.ci = TaskCiChecks::All;
    store.put_task_policy(project, &policy).unwrap();
    json!([{"kind": "mail"}, {"kind": "ci", "project_id": project, "head": "a".repeat(40)}])
}

/// A worker at `work` has ended its turn beside this wait, which the client names as `command`.
/// Looks at it when a person's minute is over and an hour later. Returns the end of the turn.
async fn ends_its_turn(
    core: &Core,
    (worker, work): (&Agent, &Work),
    command: &str,
    conditions: &Value,
) -> i64 {
    let _wait = worker.hears(core, worker.launch.pid, conditions).await;
    let wait = json!({"id": "b1", "type": "shell", "status": "running", "command": command});
    let named = json!({"background_tasks": [wait], "session_crons": []});
    worker.reports(core, "Stop", named);
    let since = worker.since(core);
    worker.looks(core, since + MINUTE - 1);
    assert!(work.rows(core).is_empty(), "a person has a minute");
    for at in [since + MINUTE, since + 61 * MINUTE] {
        worker.looks(core, at);
    }
    assert!(work.warnings(core).is_empty());
    since
}

/// Event: a worker asks in plain text and ends its turn beside its open wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_that_only_waits_for_its_mail_has_stopped() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let mail = json!([{"kind": "mail"}]);
    let since = ends_its_turn(&core, (&worker, &work), "ade event wait", &mail).await;
    let due = since + MINUTE;
    let record = json!({"reason": "turn_ended", "evidence": "turn_report", "at": timestamp(due)});
    let what = "It ended its turn and did not hand in the task.";
    let notice = work.notice("worker", what, since, None, due);
    work.told_once(&core, &record, &notice);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_that_also_waits_for_checks_has_not_stopped() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let checks = mail_and_checks(&core, &team.project);
    let command = "ade event wait --ci abc123";
    ends_its_turn(&core, (&worker, &work), command, &checks).await;
    assert_eq!(work.ended(&core), Value::Null);
    assert!(work.rows(&core).is_empty() && work.told(&core).is_empty());
}

/// After Escape the client names nothing, and the tab's processes decide.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_process_of_a_wait_for_mail_is_no_work_that_a_cut_turn_left() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let _mortal = Mortal::install(&mut core);
    let (started, pids) = mpsc::channel();
    // What `build` starts in the tab is the wait here.
    core.machine.register_program(
        "build",
        Arc::new(move |ctx: ProcCtx, _| {
            started.send(ctx.pid()).unwrap();
            while let Ok(None) = ctx.sleep(Duration::from_millis(20)) {}
        }),
    );
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    worker.types(&core, "build");
    let pid = pids.recv_timeout(BOUND).unwrap();
    let escape = json!({"source": "user", "reason": "interrupt", "via": "terminal"});
    worker.reports(&core, "Interrupt", escape);
    let own = || worker.adapter(&core).turn.own_work();
    until("the process in the tab", || own() == OwnWork::GoesOn).await;
    let _wait = worker.hears(&core, pid, &json!([{"kind": "mail"}])).await;
    until("the tab without its wait", || own() == OwnWork::Nothing).await;

    let since = worker.since(&core);
    let at = now() + core.service().worker_ended_quiet_ms;
    worker.looks(&core, at);
    let record = json!({"reason": "turn_ended", "evidence": "turn_report", "at": timestamp(at)});
    let what = "It ended its turn and did not hand in the task.";
    work.told_once(
        &core,
        &record,
        &work.notice("worker", what, since, None, at),
    );
}

/// The lead has taken the task back, the worker has read that and rests beside this wait, and the
/// lead closes the task. Returns why the core kept the worker, `None` when it was removed.
async fn closes(
    core: &Core,
    (team, lead): (&mut Team, &mut Lead),
    (worker, work): (&Agent, &Work),
    conditions: &Value,
) -> Option<String> {
    // The close leaves alone what the owner has started.
    let role = text(&worker.started["role"]["id"]);
    let started = r#"UPDATE roles SET started_by = '{"kind":"cli"}' WHERE id = ?1"#;
    assert_eq!(core.db().execute(started, [&role]).unwrap(), 1);
    let recall = json!({"assignment_id": work.assignment, "why": "Nobody needs it"});
    lead.does("task.recall", recall).await;
    let _wait = worker.hears(core, worker.launch.pid, conditions).await;
    worker.stops(core);
    // The client's idle counts only for a session that ADE knows.
    until("the verified session", || {
        worker.adapter(core).binding.session.verification == AdapterVerification::Verified
    })
    .await;
    let idle = json!({"notification_type": "idle_prompt"});
    worker.reports(core, "Notification", idle);
    let rest = json!({"watch": [{"terminal_id": worker.terminal()}], "until": ["at_rest"],
        "wait_ms": 5_000});
    let rests = team.owner.req("terminal.wait", rest).await;
    assert_eq!(ok(&rests)["met"][0]["condition"], "at_rest", "{rests}");

    let close = json!({"task_id": work.task, "outcome": "abandoned"});
    lead.does("task.close", close).await;
    let removed = || -> bool {
        let removed = "SELECT removed_at IS NOT NULL FROM roles WHERE id = ?1";
        let db = core.db();
        db.query_row(removed, [&role], |row| row.get(0)).unwrap()
    };
    let kept = || {
        let trace = core.trace.0.lock().unwrap();
        trace.iter().find_map(|event| match &event.stage {
            Stage::RoleReapKept { reason, .. } => Some(reason.clone()),
            _ => None,
        })
    };
    until("the look at the closed task's worker", || {
        removed() || kept().is_some()
    })
    .await;
    let kept = kept();
    assert_eq!(removed(), kept.is_none());
    kept
}

/// Event: the work of a worker is over, it listens on, and nobody removes it by hand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_worker_is_reaped_beside_its_wait_for_mail() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let mail = json!([{"kind": "mail"}]);
    let kept = closes(&core, (&mut team, &mut lead), (&worker, &work), &mail).await;
    assert_eq!(kept, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_worker_is_kept_beside_a_wait_for_checks() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let checks = mail_and_checks(&core, &team.project);
    let kept = closes(&core, (&mut team, &mut lead), (&worker, &work), &checks).await;
    assert_eq!(kept.as_deref(), Some("waiting"));
}
