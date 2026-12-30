//! A press that failed (tasks.md 2.4). Somebody asked for the stopped agent on another account, and
//! it runs nowhere now. The stop from before the press is still why it is down.
use super::*;
use crate::supervisor::{duty, now};
use crate::wire::accounts::MoveOutcome;
use TaskWorkerEndedReason as Reason;

/// What stood on the open work of this tab's agent before the press.
#[derive(Default)]
pub(crate) struct Stood {
    /// The agent's last start until then.
    generation: u64,
    /// The task, the assignment and its record.
    work: Vec<(String, String, TaskWorkerEnded)>,
}

/// Read it before the move starts anybody: each start clears the record.
pub(crate) fn stood(store: &Store, terminal: &str) -> Stood {
    read(store, terminal).unwrap_or_default()
}

fn read(store: &Store, terminal: &str) -> Result<Stood, TaskFault> {
    let mut work = Vec::new();
    let row = store.terminal(terminal).map_err(|_| internal())?;
    let role = store.role_id(terminal).map_err(|_| internal())?;
    let (Some(row), Some(role)) = (row, role) else {
        return Ok(Stood::default());
    };
    for id in store.task_open_for_role(&role).map_err(|_| internal())? {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        for one in chain::assignments(store, &task)? {
            if held_by(&one, &role, terminal, row.generation)
                && let Some(ended) = one.worker_ended.filter(|ended| kept(ended.reason))
            {
                work.push((id.clone(), one.id, ended));
            }
        }
    }
    Ok(Stood {
        generation: row.generation,
        work,
    })
}

/// The stops that a start answers. After any other the agent stood at its prompt.
const fn kept(reason: Reason) -> bool {
    matches!(
        reason,
        Reason::NoAccount
            | Reason::AtLimit
            | Reason::LimitReset
            | Reason::GateStop
            | Reason::AccountRemoved
            | Reason::Exited
            | Reason::StoppedByPerson
    )
}

/// The press has failed. Where the agent is down and nobody goes on with it, its work keeps the
/// reason and the time of the stop, and whoever gave it out hears once of that stop that it stays. A
/// press that was refused before it started anybody puts no earlier stop back and sends no notice;
/// the ordinary change of a wait still applies.
pub(crate) fn failed_press(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    move_id: &str,
    stood: Stood,
) {
    // What was promised meanwhile follows first.
    account_follows(service, store, terminal);
    if stays(service, store, terminal, move_id, stood).is_err() {
        service.trace("tasks.failed_press_record_failed");
    }
}

fn stays(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    move_id: &str,
    stood: Stood,
) -> Result<(), TaskFault> {
    let row = store.terminal(terminal).map_err(|_| internal())?;
    let role = store.role_id(terminal).map_err(|_| internal())?;
    let (Some(row), Some(role)) = (row.filter(|row| row.closed_at.is_none()), role) else {
        return Ok(());
    };
    let n = row.generation;
    if n == stood.generation {
        return Ok(());
    }
    let tried = store.generation(terminal, n).map_err(|_| internal())?;
    let Some(tried) = tried.filter(|tried| tried.ended_at.is_some()) else {
        return Ok(());
    };
    // Whoever stopped it during the press is told of as a stop of its own.
    let mark = store.recovery_mark(terminal, n).map_err(|_| internal())?;
    if mark.stop.is_some() {
        return Ok(());
    }
    let goes_on = duty::brings_back(store, &role, &tried).map_err(|_| internal())?;
    let failed_start = failed_start(store, move_id);
    for (id, assignment, before) in stood.work {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some(assignment) = assignments
            .iter()
            .find(|one| one.id == assignment && held_by(one, &role, terminal, n))
        else {
            continue;
        };
        let stands = match &assignment.worker_ended {
            Some(left) if left.reason != before.reason || left.goes_on == Some(true) => continue,
            Some(left) => left.clone(),
            None => before,
        };
        let mut overloaded = false;
        let mut ended = TaskWorkerEnded {
            goes_on: goes_on.then_some(true),
            ..stands
        };
        match ended.reason {
            Reason::NoAccount => {
                let block = store.active_move_block(terminal).map_err(|_| internal())?;
                let way = WayOn::of(store, &role, terminal, block.as_ref(), now())
                    .map_err(|_| internal())?;
                overloaded = way.overloaded;
                ended.until = way.until;
                ended.goes_on = way.goes_on.then_some(true);
                ended.wait_over = way.wait_over.then_some(true);
                ended.unanswered = way.unanswered;
            }
            // A limit keeps its reset: the notice after it is told from the record.
            Reason::AtLimit | Reason::LimitReset => {}
            _ => {
                let ahead = |until: &Timestamp| millis(until).is_ok_and(|until| until > now());
                ended.until = ended.until.filter(ahead);
            }
        }
        let told = store
            .told_after_a_press(&id, &assignment.id, &ended)
            .map_err(|_| internal())?;
        let own_without_failed_return =
            ended.reason == Reason::StoppedByPerson && failed_start.is_none();
        if own_without_failed_return || ended.goes_on == Some(true) || told {
            write(service, store, &task, assignment, Some(ended))?;
            continue;
        }
        let at = now().max(millis(&task.summary.updated_at).map_err(|_| internal())?);
        let since = millis(&ended.at).map_err(|_| internal())?;
        let told = Told {
            ended,
            since,
            overloaded,
            cause: Some(TaskEventDataCause::Move),
            failed_start: failed_start.as_deref(),
            move_refusal: None,
            settle_gate: None,
        };
        tell_record(service, store, task, &assignments, assignment, told, at)?;
    }
    Ok(())
}

fn failed_start(store: &Store, move_id: &str) -> Option<String> {
    let movement = store.account_move(move_id).ok().flatten()?;
    if movement.outcome != Some(MoveOutcome::OldLost) {
        return None;
    }
    let label = |id, fallback: &str| {
        store
            .account(id)
            .ok()
            .flatten()
            .map_or_else(|| fallback.to_owned(), |row| row.account.label)
    };
    let target = label(&movement.to_account_id, "the requested account");
    let previous = label(&movement.from_account_id, "the previous account");
    Some(format!(
        "The start on {target} failed, and the agent could not be brought back on {previous}. \
         It is stopped."
    ))
}
