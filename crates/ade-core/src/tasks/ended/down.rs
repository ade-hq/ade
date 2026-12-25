//! An agent whose process ended at its limit. Nobody looks at it again, so what comes of the reset is
//! told from here (tasks.md 2.4).
use super::*;
use crate::{
    agents::standing::proves_reset,
    store::EndReason,
    supervisor::{duty, now},
    wire::accounts::AccountLimitReading,
};

/// One ended agent, after the reset that its work waits for.
struct Down {
    role: String,
    terminal: String,
    generation: u64,
    /// A person stopped it, so they know that it is not running.
    by_person: bool,
    /// The recovery still has it in hand.
    goes_on: bool,
    reading: Option<AccountLimitReading>,
}

impl Down {
    fn of(store: &Store, terminal: &str) -> Result<Option<Self>, StoreError> {
        let (Some(row), Some(role)) = (store.terminal(terminal)?, store.role_id(terminal)?) else {
            return Ok(None);
        };
        let Some(ended) = store
            .generation(terminal, row.generation)?
            .filter(|ended| ended.ended_at.is_some())
        else {
            return Ok(None);
        };
        // A move or a handover is somebody's answer to the stop.
        if store.running_move(&role)?.is_some() || store.unfinished_handover(&role)?.is_some() {
            return Ok(None);
        }
        let adapter = store.claude_generation(terminal, ended.n)?;
        let by_plan = adapter.as_ref().is_some_and(Generation::stopped_by_plan);
        let by_person = store.recovery_mark(terminal, ended.n)?.stop.is_some()
            || (ended.end_reason == Some(EndReason::Closed) && !by_plan)
            || adapter.is_some_and(|adapter| adapter.stood_where_a_person_stopped());
        let reading = match store.claude_account(terminal, ended.n)? {
            Some(bound) => store
                .account(&bound.account_id)?
                .and_then(|account| account.account.limits),
            None => None,
        };
        Ok(Some(Self {
            goes_on: duty::brings_back(store, &role, &ended)?,
            generation: ended.n,
            terminal: terminal.into(),
            role,
            by_person,
            reading,
        }))
    }

    fn holds(&self, assignment: &TaskAssignment) -> bool {
        assignment.state == TaskAssignmentState::Open
            && matches!(assignment.purpose, TaskPurpose::Work | TaskPurpose::Review)
            && matches!(&assignment.holder, TaskHolder::Role { role_id } if *role_id == self.role)
            && assignment.generations.last().is_some_and(|last| {
                last.terminal_id == self.terminal && last.generation == self.generation
            })
    }

    /// `None` while the reset is to come, or while the core can still find out about it.
    fn stop(&self, previous: &TaskWorkerEnded, started: Millis, at: Millis) -> Option<Stop> {
        use TaskWorkerEndedEvidence::ProcessExit;
        use TaskWorkerEndedReason::{AtLimit, LimitReset};
        if previous.reason != AtLimit || previous.wait_over == Some(true) {
            return None;
        }
        let until = millis(previous.until.as_deref()?).ok()?;
        let proved = self
            .reading
            .as_ref()
            .is_some_and(|reading| proves_reset(reading, until));
        // The recovery starts it after the reset, and not before the core runs again.
        let bound = if self.goes_on {
            until.max(started).saturating_add(DECIDE_BOUND)
        } else if proved {
            until
        } else {
            until.saturating_add(DECIDE_BOUND)
        };
        if at < bound {
            return None;
        }
        Some(if proved {
            Stop::new(LimitReset, ProcessExit, until, bound)
        } else {
            let since = millis(&previous.at).unwrap_or(until);
            Stop {
                until: previous.until.clone(),
                goes_on: self.goes_on,
                wait_over: true,
                ..Stop::new(AtLimit, ProcessExit, since, bound)
            }
        })
    }
}

/// Tells once that the reset of an ended agent has come, or was due, and that it does not run.
pub(crate) fn resets_due(service: &Service, store: &mut Store) {
    let started = millis(&service.status_data().core.started_at).unwrap_or(i64::MAX);
    let tabs = store.ended_at_limit().map_err(|_| internal());
    let told = tabs.and_then(|tabs| {
        tabs.iter()
            .try_for_each(|terminal| reset_due(service, store, terminal, started, now()))
    });
    if told.is_err() {
        service.trace("tasks.own_stop_failed");
    }
}

fn reset_due(
    service: &Service,
    store: &mut Store,
    terminal: &str,
    started: Millis,
    at: Millis,
) -> Result<(), TaskFault> {
    let Some(down) = Down::of(store, terminal).map_err(|_| internal())? else {
        return Ok(());
    };
    for id in store
        .task_open_for_role(&down.role)
        .map_err(|_| internal())?
    {
        let task = chain::find(store, &Caller::Owner, "worker_ended", &id)?;
        let assignments = chain::assignments(store, &task)?;
        let Some(assignment) = assignments.iter().find(|one| down.holds(one)) else {
            continue;
        };
        let Some(previous) = &assignment.worker_ended else {
            continue;
        };
        let Some(stop) = down.stop(previous, started, at) else {
            continue;
        };
        if down.by_person {
            replace(service, store, &task, assignment, previous, &stop)?;
        } else {
            tell(service, store, task, &assignments, assignment, &stop, at)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::accounts::{LimitSource, LimitVerdict};

    const RESET: Millis = 1_797_000_000_000;

    fn told(goes_on: bool, proved: bool, started: Millis, at: Millis) -> Option<(bool, bool)> {
        let down = Down {
            role: "role".into(),
            terminal: "tab".into(),
            generation: 1,
            by_person: false,
            goes_on,
            reading: proved.then(|| AccountLimitReading {
                source: LimitSource::ClaudeUsageControl,
                read_at: timestamp(RESET + 1),
                verdict: LimitVerdict::Room,
                windows: vec![],
                codex_credits: None,
                codex_reset_grants: None,
                incomplete: false,
            }),
        };
        let previous = Stop {
            until: Some(timestamp(RESET)),
            ..Stop::new(
                TaskWorkerEndedReason::AtLimit,
                TaskWorkerEndedEvidence::AdapterState,
                RESET - DECIDE_BOUND,
                RESET - DECIDE_BOUND,
            )
        }
        .record(RESET - DECIDE_BOUND);
        let stop = down.stop(&previous, started, at)?;
        assert_eq!(stop.evidence, TaskWorkerEndedEvidence::ProcessExit);
        let reset = stop.reason == TaskWorkerEndedReason::LimitReset;
        assert_eq!(
            stop.wait_over, !reset,
            "only a proof says that it has reset"
        );
        let record = stop.record(at);
        assert!(down.stop(&record, started, i64::MAX).is_none(), "twice");
        Some((reset, stop.goes_on))
    }

    #[test]
    fn an_ended_agent_is_told_when_nobody_can_still_go_on_with_it() {
        let before = RESET - 1;
        let bound = RESET + DECIDE_BOUND;
        // Nobody brings it back: a proof counts at once, and without one the time decides.
        assert_eq!(told(false, true, 0, before), None);
        assert_eq!(told(false, true, 0, RESET), Some((true, false)));
        assert_eq!(told(false, false, 0, bound - 1), None);
        assert_eq!(told(false, false, 0, bound), Some((false, false)));
        // The recovery has its time from the reset, or from the start of the core after it.
        assert_eq!(told(true, true, 0, bound - 1), None);
        assert_eq!(told(true, true, 0, bound), Some((true, false)));
        assert_eq!(told(true, false, 0, bound), Some((false, true)));
        let started = RESET + 5 * DECIDE_BOUND;
        assert_eq!(told(true, false, started, started), None);
        let later = started + DECIDE_BOUND;
        assert_eq!(told(true, false, started, later), Some((false, true)));
    }
}
