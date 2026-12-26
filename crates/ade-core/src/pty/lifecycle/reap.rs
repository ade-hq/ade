//! Remove finished workers and reviewers after fencing their generation.

use std::collections::HashSet;

use super::{
    Arc, Manager, Result, Service, Session, SharedStore, State, StopOutcome, Store, Survivors,
    error, internal, invalid, not_found, now, roles, store_failure, terminal,
};
use crate::{
    agents::turn_end::holds_until,
    control::approvals::{Request, Terms},
    ipc::{Caller, Fault, control::grants::check_role_mutation},
    pty::{input::Writer, rest::Rest},
    supervisor::timestamp,
    wire::{
        agents::{AdapterHandoverRunning, AdapterRole},
        common::{Error, ErrorCode, Principal},
        control::{
            ControlApprovalSubject, ControlKeepReason as Reason, ControlKept, ControlReaped,
            ControlSet, ControlStartedBy, ReapArgs, ReapResult,
        },
        tasks::{TaskHolder, TaskPurpose, TaskSummary},
    },
};
use serde_json::json;

const REAP_LIMIT: usize = 20;

struct Policy<'a> {
    principal: Option<&'a Principal>,
    by: Option<&'a TaskHolder>,
    journal: bool,
    dry_run: bool,
}

impl Policy<'_> {
    fn pass<'a>(&self, service: &'a Service) -> Result<Option<crate::lan::Pass<'a>>> {
        self.principal
            .map(|principal| service.lan.fence.pass(principal))
            .transpose()
            .map_err(|_| Fault::CapabilityRevoked.into_error())
    }
}

impl Manager {
    pub(crate) fn reap_roles(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        caller: &Caller,
        principal: &Principal,
        args: &ReapArgs,
        approval: &Request,
    ) -> Result<ReapResult> {
        let ids = args.role_ids.as_deref();
        if ids.is_some_and(|ids| !(1..=REAP_LIMIT).contains(&ids.len())) {
            return Err(invalid("/args/role_ids"));
        }
        let operations = self.project_role_operations(&args.project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let _turn = roles::repository_turn(service, store, &args.project_id)?;
        let by = crate::tasks::caller_holder(caller);
        let policy = Policy {
            principal: Some(principal),
            by: by.as_ref(),
            journal: ids.is_none(),
            dry_run: args.dry_run.unwrap_or(false),
        };
        let (candidates, more) = {
            let store = store.lock().expect("store poisoned");
            let _pass = policy.pass(service)?;
            let (candidates, more, named) = candidates(&store, principal, &args.project_id, ids)?;
            let keys = candidates[..named]
                .iter()
                .map(|role| role.key.as_str())
                .collect::<Vec<_>>();
            let terms = Terms {
                project: args.project_id.clone(),
                subject: ControlApprovalSubject {
                    text: (!keys.is_empty()).then(|| keys.join(", ")),
                    ..Default::default()
                },
                reasons: approval.cli_write(),
            };
            let checked = service.approvals.check(service, &store, approval, terms)?;
            service.approvals.consume(service, &checked);
            (candidates, more)
        };
        Ok(self.reap_candidates(service, store, candidates, &policy, more))
    }

    /// A committed close authorizes reaping its workers and reviewers. The
    /// caller that closed the task need not have manual reap scope over them.
    pub(crate) fn reap_after_close(
        &self,
        service: &Service,
        store: &SharedStore,
        caller: &Caller,
        task: &TaskSummary,
    ) {
        let reap = || {
            let operations = self.project_role_operations(&task.project_id);
            let _order = operations.lock().expect("role operations poisoned");
            let _turn = roles::repository_turn(service, store, &task.project_id)?;
            let candidates = {
                let store = store.lock().expect("store poisoned");
                let mut seen = HashSet::new();
                let mut candidates = Vec::new();
                for assignment in store.task_assignments(&task.id).map_err(store_failure)? {
                    if matches!(assignment.purpose, TaskPurpose::Work | TaskPurpose::Review)
                        && let TaskHolder::Role { role_id } = assignment.holder
                        && seen.insert(role_id.clone())
                        && let Some(role) = store.role(&role_id).map_err(store_failure)?
                        && role.project_id == task.project_id
                    {
                        candidates.push(role);
                    }
                }
                candidates
            };
            let by = crate::tasks::caller_holder(caller);
            let policy = Policy {
                principal: None,
                by: by.as_ref(),
                journal: true,
                dry_run: false,
            };
            Ok::<_, Error<ErrorCode>>(
                self.reap_candidates(service, store, candidates, &policy, false),
            )
        };
        let trace = |role, reason| {
            service.platform.trace.emit(
                "ade-core",
                None,
                ade_platform::Stage::RoleReapKept {
                    task: task.key.clone(),
                    role,
                    reason,
                },
            );
        };
        match reap() {
            Ok(result) => {
                for kept in result.kept {
                    let reason = json!(kept.reason);
                    trace(
                        Some(kept.key),
                        reason.as_str().expect("reason is a string").into(),
                    );
                }
            }
            Err(_) => trace(None, "failed".into()),
        }
    }

    fn reap_candidates(
        &self,
        service: &Service,
        store: &SharedStore,
        candidates: Vec<AdapterRole>,
        policy: &Policy<'_>,
        more: bool,
    ) -> ReapResult {
        let mut result = ReapResult {
            reaped: Vec::new(),
            kept: Vec::new(),
            more,
        };
        for role in candidates {
            match self.reap_one(service, store, &role, policy) {
                Ok(Reaped::Done(outcome)) => result.reaped.push(ControlReaped {
                    role_id: role.id,
                    key: role.key,
                    worktree_id: role.worktree_id,
                    outcome,
                }),
                Ok(Reaped::Keep(reason, until)) => result.kept.push(ControlKept {
                    role_id: role.id,
                    key: role.key,
                    reason,
                    until,
                    command_since: None,
                    error: None,
                }),
                Ok(Reaped::Runs { since, until }) => result.kept.push(ControlKept {
                    role_id: role.id,
                    key: role.key,
                    reason: Reason::Background,
                    until: Some(timestamp(until)),
                    command_since: Some(timestamp(since)),
                    error: None,
                }),
                Err(error) => result.kept.push(ControlKept {
                    role_id: role.id,
                    key: role.key,
                    reason: Reason::Failed,
                    until: None,
                    command_since: None,
                    error: Some(Error {
                        code: serde_json::to_value(error.code)
                            .expect("code serializes")
                            .as_str()
                            .expect("code is a string")
                            .into(),
                        message: error.message,
                        retryable: error.retryable,
                        admitted: error.admitted,
                        details: error.details,
                    }),
                }),
            }
        }
        result
    }

    fn reap_one(
        &self,
        service: &Service,
        store: &SharedStore,
        role: &AdapterRole,
        policy: &Policy<'_>,
    ) -> Result<Reaped> {
        let dry_run = policy.dry_run;
        let session = {
            let mut store = store.lock().expect("store poisoned");
            if let Some(why) = protected(service, &store, role, policy.journal)? {
                return Ok(why);
            }
            let _pass = policy.pass(service)?;
            let Some(id) = &role.terminal_id else {
                if !dry_run {
                    self.finish_role_removal(
                        service,
                        &mut store,
                        role,
                        None,
                        (policy.by, false),
                        None,
                    )?;
                }
                return Ok(Reaped::Done(StopOutcome::AlreadyExited));
            };
            self.session(&terminal(&store, id)?)?
        };
        let _lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let process = session.running();
        {
            let store = store.lock().expect("store poisoned");
            if let Some(why) = protected(service, &store, role, policy.journal)? {
                return Ok(why);
            }
            let _pass = policy.pass(service)?;
            if let Some(why) = self.reap_rest(service, &store, role, &session, policy)? {
                return Ok(why);
            }
        }
        if dry_run {
            return Ok(Reaped::Done(if process.is_some() {
                StopOutcome::Graceful
            } else {
                StopOutcome::AlreadyExited
            }));
        }
        // recovery.md: a reap cancels pending recovery before the process ends.
        crate::supervisor::duty::cancel_on_stop(
            service,
            &mut store.lock().expect("store poisoned"),
            &role.id,
            crate::supervisor::recovery_reason::RecoveryEndReason::Reaped,
        )
        .map_err(store_failure)?;
        if let Some(process) = &process {
            self.stop_role_generation(service, store, &session, process.generation, None)?;
        }
        let mut store = store.lock().expect("store poisoned");
        if let Some(why) = protected(service, &store, role, policy.journal)? {
            return Ok(why);
        }
        let row = terminal(&store, &session.id)?;
        let outcome = if process.is_some() {
            let generation = store
                .generation(&session.id, row.generation)
                .map_err(store_failure)?
                .ok_or_else(internal)?;
            if generation.survivors != Survivors::None {
                return Err(error(
                    ErrorCode::Unavailable,
                    "The generation may still have processes",
                    false,
                    json!({}),
                ));
            }
            if generation.forced == Some(true) {
                StopOutcome::Forced
            } else {
                StopOutcome::Graceful
            }
        } else {
            StopOutcome::AlreadyExited
        };
        if row.state == State::Closed {
            return Ok(Reaped::Keep(Reason::Gone, None));
        }
        let _pass = policy.pass(service)?;
        self.finish_role_removal(
            service,
            &mut store,
            role,
            Some((&session, row)),
            (policy.by, false),
            None,
        )?;
        Ok(Reaped::Done(outcome))
    }

    fn reap_rest(
        &self,
        service: &Service,
        store: &Store,
        role: &AdapterRole,
        session: &Session,
        policy: &Policy<'_>,
    ) -> Result<Option<Reaped>> {
        if session.moving().is_some()
            || role
                .handover
                .as_ref()
                .is_some_and(|handover| handover.running != AdapterHandoverRunning::None)
        {
            return Ok(Some(Reaped::Keep(Reason::Busy, None)));
        }
        let Some(process) = session.running() else {
            return Ok(None);
        };
        if store
            .return_stop(&session.id, process.generation)
            .map_err(store_failure)?
            .is_some()
        {
            return Ok(Some(Reaped::Keep(Reason::Busy, None)));
        }
        let adapter = store
            .claude_generation(&session.id, process.generation)
            .map_err(store_failure)?;
        let rest = adapter
            .as_ref()
            .map(|adapter| self.role_rest(&session.id, adapter));
        // The client confirms idle beside a command of the agent too (control.md 7.1). By the
        // journal every task of the role is closed, so nobody waits for the command then.
        if !policy.journal
            && let Some(adapter) = &adapter
            && matches!(rest, Some(Rest::Ready { .. }))
            && let Some(since) = process.work_since(service, adapter, &session.id)
            && let Some(until) = holds_until(since, now())
        {
            return Ok(Some(Reaped::Runs { since, until }));
        }
        Ok(fence_rest(rest, &process.writer, policy.dry_run)
            .map(|reason| Reaped::Keep(reason, None)))
    }
}

fn fence_rest(rest: Option<Rest<'_>>, writer: &Writer, dry_run: bool) -> Option<Reason> {
    match rest {
        Some(Rest::Ready { last_write, .. }) if dry_run || writer.stop_if_unchanged(last_write) => {
            None
        }
        Some(Rest::Ready { .. } | Rest::DraftPossible) => Some(Reason::DraftPossible),
        Some(Rest::NeedsOwner) => Some(Reason::NeedsOwner),
        Some(Rest::NoSource) | None => Some(Reason::NoSource),
        Some(Rest::Working) => Some(Reason::Working),
    }
}

enum Reaped {
    Done(StopOutcome),
    Keep(Reason, Option<String>),
    /// A command of the agent's own runs and keeps the role until then.
    Runs {
        since: i64,
        until: i64,
    },
}

fn candidates(
    store: &Store,
    principal: &Principal,
    project: &str,
    ids: Option<&[String]>,
) -> Result<(Vec<AdapterRole>, bool, usize)> {
    if let Some(ids) = ids {
        let mut seen = HashSet::new();
        let roles = ids
            .iter()
            .filter(|id| seen.insert(id.as_str()))
            .map(|id| {
                check_role_mutation(store, principal, "role.reap", id)?;
                store
                    .role_record(id, true)
                    .map_err(store_failure)?
                    .filter(|role| role.project_id == project)
                    .ok_or_else(|| not_found("role", id))
            })
            .collect::<Result<Vec<_>>>()?;
        let named = roles.len();
        return Ok((roles, false, named));
    }
    let mut candidates = Vec::new();
    let mut kept = Vec::new();
    for role in store.roles(Some(project), false).map_err(store_failure)? {
        if !is_worker_or_reviewer(&role) {
            continue;
        }
        match check_role_mutation(store, principal, "role.reap", &role.id) {
            Ok(()) => {
                let control = role
                    .control
                    .as_ref()
                    .expect("a worker or reviewer has control");
                let always_kept = role.standing.is_some()
                    || control.started_by == ControlStartedBy::Owner
                    || control
                        .keep
                        .as_ref()
                        .is_some_and(|keep| keep.until.is_none())
                    || store
                        .task_history_open(&role.id)
                        .map_err(store_failure)?
                        .is_none();
                if always_kept {
                    kept.push(role);
                } else {
                    candidates.push(role);
                    if candidates.len() > REAP_LIMIT {
                        break;
                    }
                }
            }
            Err(error) if error.code == ErrorCode::PermissionDenied => {}
            Err(error) => return Err(error),
        }
    }
    let more = candidates.len() + kept.len() > REAP_LIMIT;
    // A question about them names these alone: the rest of the list stays whatever is answered.
    let named = candidates.len().min(REAP_LIMIT);
    candidates.extend(
        kept.into_iter()
            .take(REAP_LIMIT.saturating_sub(candidates.len())),
    );
    candidates.truncate(REAP_LIMIT);
    Ok((candidates, more, named))
}

fn is_worker_or_reviewer(role: &AdapterRole) -> bool {
    role.control
        .as_ref()
        .is_some_and(|control| matches!(control.set, ControlSet::Worker | ControlSet::Reviewer))
}

fn protected(
    service: &Service,
    store: &Store,
    role: &AdapterRole,
    journal: bool,
) -> Result<Option<Reaped>> {
    if role.removed_at.is_some() {
        return Ok(Some(Reaped::Keep(Reason::Gone, None)));
    }
    let control = role.control.as_ref();
    if role.standing.is_some() || !is_worker_or_reviewer(role) {
        return Ok(Some(Reaped::Keep(Reason::Standing, None)));
    }
    if let Some(keep) = control.and_then(|control| control.keep.as_ref())
        && keep.until.as_deref().is_none_or(|until| {
            chrono::DateTime::parse_from_rfc3339(until)
                .is_ok_and(|until| until.timestamp_millis() > now())
        })
    {
        return Ok(Some(Reaped::Keep(Reason::Kept, keep.until.clone())));
    }
    if store
        .task_busy_role(&role.id)
        .map_err(store_failure)?
        .is_some()
    {
        return Ok(Some(Reaped::Keep(Reason::TaskOpen, None)));
    }
    if journal {
        if control.is_some_and(|control| control.started_by == ControlStartedBy::Owner) {
            return Ok(Some(Reaped::Keep(Reason::OwnerStarted, None)));
        }
        match store.task_history_open(&role.id).map_err(store_failure)? {
            Some(true) => return Ok(Some(Reaped::Keep(Reason::TaskOpen, None))),
            None => return Ok(Some(Reaped::Keep(Reason::NoTask, None))),
            Some(false) => {}
        }
        if service.mail.waits.open_for_role(&role.id) {
            return Ok(Some(Reaped::Keep(Reason::Waiting, None)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_platform::{PlatformError, PtyInput, fake};
    use std::time::Duration;

    struct Input;
    impl PtyInput for Input {
        fn write(
            &mut self,
            bytes: &[u8],
            _: Duration,
        ) -> std::result::Result<usize, PlatformError> {
            Ok(bytes.len())
        }
    }

    #[test]
    fn input_reserved_after_rest_check_keeps_the_named_role() {
        let temp = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(temp.path())).unwrap();
        let writer = Writer::start(
            Box::new(Input),
            32,
            "reap-fixture".into(),
            platform.trace,
            Arc::default(),
        );
        let last_write = writer.last_write();
        assert!(writer.resting_since(last_write));
        let input = writer.reserve_input(1).unwrap();
        let rest = || {
            Some(Rest::Ready {
                at: "2026-01-02T12:00:00.000Z",
                last_write,
            })
        };
        assert_eq!(
            fence_rest(rest(), &writer, false),
            Some(Reason::DraftPossible)
        );
        drop(input);
        assert!(fence_rest(rest(), &writer, true).is_none());
        assert!(writer.resting_since(last_write));
        assert!(fence_rest(rest(), &writer, false).is_none());
        assert!(writer.reserve_input(1).is_err());
    }
}
