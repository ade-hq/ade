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
