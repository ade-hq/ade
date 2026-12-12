//! Remove named worker and reviewer roles only after fencing a finished generation.

use std::collections::HashSet;

use super::{
    Arc, Manager, Result, Service, Session, SharedStore, State, StopOutcome, Store, Survivors,
    error, internal, invalid, not_found, now, roles, store_failure, terminal,
};
use crate::{
    control::approvals::{Request, Terms},
    ipc::{Caller, Fault, control::grants::check_role_mutation},
    pty::{input::Writer, rest::Rest},
    wire::{
        agents::{AdapterHandoverRunning, AdapterRole},
        common::{Error, ErrorCode, Principal},
        control::{
            ControlApprovalSubject, ControlKeepReason as Reason, ControlKept, ControlReaped,
            ControlSet, ReapArgs, ReapResult,
        },
        tasks::TaskHolder,
    },
};
use serde_json::json;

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
        let ids = args.role_ids.as_deref().ok_or_else(|| {
            error(
                ErrorCode::Unsupported,
                "Reap requires named roles",
                false,
                json!({"what":"reap_without_role_ids"}),
            )
        })?;
        if !(1..=20).contains(&ids.len()) {
            return Err(invalid("/args/role_ids"));
        }
        let operations = self.project_role_operations(&args.project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let _turn = roles::repository_turn(service, store, &args.project_id)?;
        let by = crate::tasks::caller_holder(caller);
        let candidates = {
            let store = store.lock().expect("store poisoned");
            let _pass = service
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            let mut seen = HashSet::new();
            let candidates = ids
                .iter()
                .filter(|id| seen.insert(id.as_str()))
                .map(|id| {
                    check_role_mutation(&store, principal, "role.reap", id)?;
                    store
                        .role_record(id, true)
                        .map_err(store_failure)?
                        .filter(|role| role.project_id == args.project_id)
                        .ok_or_else(|| not_found("role", id))
                })
                .collect::<Result<Vec<_>>>()?;
            let keys = candidates
                .iter()
                .map(|role| role.key.as_str())
                .collect::<Vec<_>>();
            let terms = Terms {
                project: args.project_id.clone(),
                subject: ControlApprovalSubject {
                    text: Some(keys.join(", ")),
                    ..Default::default()
                },
                reasons: approval.cli_write(),
            };
            let checked = service.approvals.check(service, &store, approval, terms)?;
            service.approvals.consume(service, &checked);
            candidates
        };
        let mut result = ReapResult {
            reaped: Vec::new(),
            kept: Vec::new(),
            more: false,
        };
        for role in candidates {
            let dry_run = args.dry_run.unwrap_or(false);
            match self.reap_one(service, store, principal, &role, by.as_ref(), dry_run) {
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
                    error: None,
                }),
                Err(error) => result.kept.push(ControlKept {
                    role_id: role.id,
                    key: role.key,
                    reason: Reason::Failed,
                    until: None,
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
        Ok(result)
    }

    fn reap_one(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &Principal,
        role: &AdapterRole,
        by: Option<&TaskHolder>,
        dry_run: bool,
    ) -> Result<Reaped> {
        let session = {
            let mut store = store.lock().expect("store poisoned");
            if let Some(why) = protected(&store, role)? {
                return Ok(why);
            }
            let _pass = service
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            let Some(id) = &role.terminal_id else {
                if !dry_run {
                    self.finish_role_removal(service, &mut store, role, None, by, None)?;
                }
                return Ok(Reaped::Done(StopOutcome::AlreadyExited));
            };
            self.session(&terminal(&store, id)?)?
        };
        let _lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let process = session.running();
        {
            let store = store.lock().expect("store poisoned");
            if let Some(why) = protected(&store, role)? {
                return Ok(why);
            }
            let _pass = service
                .lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())?;
            if let Some(why) = self.reap_rest(&store, role, &session, dry_run)? {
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
        if let Some(process) = &process {
            self.stop_role_generation(service, store, &session, process.generation)?;
        }
        let mut store = store.lock().expect("store poisoned");
        if let Some(why) = protected(&store, role)? {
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
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        self.finish_role_removal(service, &mut store, role, Some((&session, row)), by, None)?;
        Ok(Reaped::Done(outcome))
    }

    fn reap_rest(
        &self,
        store: &Store,
        role: &AdapterRole,
        session: &Session,
        dry_run: bool,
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
        let last_write = process.writer.last_write();
        let rest = store
            .claude_generation(&session.id, process.generation)
            .map_err(store_failure)?;
        let rest = rest
            .as_ref()
            .map(|adapter| self.role_rest(&session.id, adapter));
        Ok(fence_rest(rest, &process.writer, last_write, dry_run)
            .map(|reason| Reaped::Keep(reason, None)))
    }
}

fn fence_rest(
    rest: Option<Rest<'_>>,
    writer: &Writer,
    last_write: Option<i64>,
    dry_run: bool,
) -> Option<Reason> {
    match rest {
        Some(Rest::Ready { .. }) if dry_run || writer.stop_if_unchanged(last_write) => None,
        Some(Rest::Ready { .. } | Rest::DraftPossible) => Some(Reason::DraftPossible),
        Some(Rest::NeedsOwner) => Some(Reason::NeedsOwner),
        Some(Rest::NoSource) | None => Some(Reason::NoSource),
        Some(Rest::Working) => Some(Reason::Working),
    }
}

enum Reaped {
    Done(StopOutcome),
    Keep(Reason, Option<String>),
}

fn protected(store: &Store, role: &AdapterRole) -> Result<Option<Reaped>> {
    if role.removed_at.is_some() {
        return Ok(Some(Reaped::Keep(Reason::Gone, None)));
    }
    let control = role.control.as_ref();
    if role.standing.is_some()
        || !control
            .is_some_and(|control| matches!(control.set, ControlSet::Worker | ControlSet::Reviewer))
    {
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
            })
        };
        assert_eq!(
            fence_rest(rest(), &writer, last_write, false),
            Some(Reason::DraftPossible)
        );
        drop(input);
        assert!(fence_rest(rest(), &writer, last_write, true).is_none());
        assert!(writer.resting_since(last_write));
        assert!(fence_rest(rest(), &writer, last_write, false).is_none());
        assert!(writer.reserve_input(1).is_err());
    }
}
