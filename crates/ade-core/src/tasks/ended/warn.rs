//! The warnings about a worker that runs (tasks.md 2.4). They stop nothing and end nothing: one
//! journal row and one notice per case, and what stands is kept in memory.

use super::*;
use crate::{
    tasks::{
        warning_text::{self, What},
        warnings::{Case, SILENT, record},
    },
    wire::agents::AdapterVerification,
};

impl Look<'_> {
    /// The last sign of life. What the terminal draws counts only where the client gives none.
    fn last_sign(&self) -> Millis {
        let verified = self.adapter.binding.session.verification == AdapterVerification::Verified;
        let drawn = self.activity.latest.filter(|_| !verified);
        self.life
            .max(self.adapter.last_input())
            .max(drawn)
            .max(self.last_wait_end)
            // The agent sleeps until then by its own word.
            .max(self.adapter.turn.wakes_at())
            .unwrap_or(self.started)
            .max(self.started)
            .max(self.state_since)
    }

    /// Something that somebody hears of in another way, or an answer that is on its way.
    fn held(&self, store: &Store) -> Result<bool, StoreError> {
        let binding = &self.adapter.binding;
        let role = &binding.role_id;
        Ok(
            matches!(binding.state, AdapterState::Ended | AdapterState::AtLimit)
                || self.wait.is_some()
                || self.activity.waiting
                || store.own_question(self.task, role)?.open
                || store.running_move(role)?.is_some()
                || store.unfinished_handover(role)?.is_some(),
        )
    }

    /// The silence that is long enough to tell, by its last sign of life.
    fn silent_since(&self, store: &Store, at: Millis) -> Result<Option<Millis>, StoreError> {
        let long = |since: Millis| since.saturating_add(SILENT) <= at;
        let sign = self.last_sign();
        if !long(sign) || self.held(store)? {
            return Ok(None);
        }
        // An answer that came late gives it the whole time again.
        let role = &self.adapter.binding.role_id;
        let answered = store.own_question(self.task, role)?.answered_at;
        let since = Some(sign).max(answered);
        Ok(since.filter(|since| long(*since)))
    }
}

/// Whether a warning was told, so the task on record is another one now.
pub(super) fn observe(
    service: &Service,
    store: &mut Store,
    of: (&TaskRecord, &[TaskAssignment], &TaskAssignment),
    look: &Look<'_>,
    stopped: bool,
    at: Millis,
) -> Result<bool, TaskFault> {
    use TaskWorkerWarningKind as Kind;
    let (task, _, assignment) = of;
    let tab = (look.terminal, look.adapter.generation);
    let warnings = &service.warnings;
    let silent = if stopped {
        None
    } else {
        look.silent_since(store, at).map_err(|_| internal())?
    };
    let over = look.adapter.turn.end.is_some();
    let settled = warnings.turn(tab, &assignment.id, over);
    let changed = match silent {
        Some(since) => {
            let case = Case::Silent(since);
            let Some(hidden) = warnings.stands_again(tab, &assignment.id, &case) else {
                let left = look.adapter.turn.command_since();
                let running = warnings.command_since(tab);
                let command = left.into_iter().chain(running).min();
                let warning = record(Kind::Silent, since, at, None, command);
                let what = match command {
                    Some(since) => What::LongCommand { since },
                    None => What::Silent { since },
                };
                tell(service, store, of, tab, (case, warning, what), at)?;
                return Ok(true);
            };
            hidden
        }
        None => warnings.heard(tab, &assignment.id),
    };
    // PROBE: the end of a warning is told to no window.
    if settled && !changed {
        show(service, store, &task.summary.id);
    }
    let repeats = warnings.repeats(tab, &assignment.id, look.started);
    let refused = warnings.refusals(tab, &assignment.id, look.started);
    if repeats.is_none() && refused.is_none() || look.held(store).map_err(|_| internal())? {
        return Ok(false);
    }
    if let Some(case) = repeats {
        let warning = record(Kind::Repeating, case.since, at, Some(case.count), None);
        let case = (case.case(), warning, What::Repeating(&case));
        tell(service, store, of, tab, case, at)?;
    } else if let Some(case) = refused {
        let warning = record(Kind::Refusals, case.since, at, Some(case.count), None);
        let case = (case.case(), warning, What::Refusals(&case));
        tell(service, store, of, tab, case, at)?;
    }
    Ok(true)
}

/// One journal row with its copy and one notice, in one transaction.
fn tell(
    service: &Service,
    store: &mut Store,
    (task, assignments, assignment): (&TaskRecord, &[TaskAssignment], &TaskAssignment),
    tab: (&str, u64),
    (case, warning, what): (Case, TaskWorkerWarning, What<'_>),
    at: Millis,
) -> Result<(), TaskFault> {
    let mut task = task.clone();
    let role = match &assignment.holder {
        TaskHolder::Role { role_id } => store.role(role_id).map_err(|_| internal())?,
        TaskHolder::Cli { .. } => None,
    };
    let role = role.as_ref().map_or("the worker", |role| &role.key);
    let text = warning_text::text(&task.summary.key, role, &what, at);
    let kind = match warning.kind {
        TaskWorkerWarningKind::Silent => "silent",
        TaskWorkerWarningKind::Repeating => "repeating",
        TaskWorkerWarningKind::Refusals => "refusals",
    };
    let mut mutation = TaskMutation::default();
    chain::event(
        &mut task,
        &mut mutation,
        TaskEventKind::WorkerWarned,
        TaskActor::Core,
        at,
        TaskEventData {
            assignment_id: Some(assignment.id.clone()),
            worker_warning: Some(warning.clone()),
            ..Default::default()
        },
    );
    chain::notice(
        &mut mutation,
        chain::dispatcher(assignments, assignment),
        TaskNoticeEvent::WorkerWarning,
        &assignment.id,
        Some(kind),
        text,
    );
    let since = store.task_max_event().map_err(|_| internal())?;
    store
        .apply(&[Change::MutateTask(&task, &mutation)])
        .map_err(|_| internal())?;
    let ids = (task.summary.id.as_str(), assignment.id.as_str());
    service.warnings.told(tab, ids, case, warning);
    crate::tasks::publish(service, store, since);
    Ok(())
}
