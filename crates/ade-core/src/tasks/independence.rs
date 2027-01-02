use serde_json::json;
use uuid::Uuid;

use super::{TaskFault, chain, invalid, record, vendors::vendor};
use crate::{
    control::consent,
    ipc::{Caller, error, internal},
    store::{AccountRecord, Millis, Store, StoreError, tasks::TaskRecord},
    strictness,
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{AccountClient, ResolveArgs, parse_limit_timestamp},
        common::{Principal, PrincipalKind},
        tasks::*,
    },
};

pub(crate) fn makers<'a>(
    generations: impl IntoIterator<Item = &'a TaskGeneration>,
) -> Vec<TaskVendor> {
    generations
        .into_iter()
        .flat_map(|generation| generation.vendors.iter().copied())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(crate) struct Authors<'a> {
    work: Vec<&'a TaskAssignment>,
    pub(crate) vendors: Vec<TaskVendor>,
}

impl<'a> Authors<'a> {
    pub(crate) fn new(assignments: &'a [TaskAssignment]) -> Self {
        let work: Vec<_> = assignments
            .iter()
            .filter(|item| item.purpose == TaskPurpose::Work)
            .collect();
        let vendors = makers(work.iter().flat_map(|item| &item.generations));
        Self { work, vendors }
    }

    pub(crate) fn reason(
        &self,
        policy: TaskIndependence,
        reviewer: &TaskHolder,
        vendors: &[TaskVendor],
    ) -> Option<&'static str> {
        if policy == TaskIndependence::None {
            return None;
        }
        if self
            .work
            .iter()
            .any(|assignment| &assignment.holder == reviewer)
        {
            return Some("same_role");
        }
        if policy == TaskIndependence::Role {
            return None;
        }
        if vendors.is_empty()
            || vendors.contains(&TaskVendor::Unknown)
            || self.vendors.contains(&TaskVendor::Unknown)
        {
            return Some("unknown_vendor");
        }
        vendors
            .iter()
            .any(|vendor| self.vendors.contains(vendor))
            .then_some("same_vendor")
    }
}

pub(crate) fn refusal(
    policy: TaskIndependence,
    reviewer_vendors: &[TaskVendor],
    author_vendors: &[TaskVendor],
    available: &[TaskVendor],
) -> TaskFault {
    error(
        TaskErrorCode::NotIndependent.into(),
        "The reviewer does not meet the task's independence policy",
        false,
        json!({"independence": policy, "vendors": reviewer_vendors,
               "author_vendors": author_vendors, "available": available}),
    )
}

pub(crate) fn review_reason(
    policy: TaskIndependence,
    authors: &Authors<'_>,
    review: &TaskReviewReceipt,
) -> Option<&'static str> {
    let TaskActor::Role { role_id, .. } = &review.by else {
        return (policy != TaskIndependence::None).then_some("same_role");
    };
    authors
        .reason(
            policy,
            &TaskHolder::Role {
                role_id: role_id.clone(),
            },
            &review.vendors,
        )
        .filter(|reason| *reason != "same_vendor" || review.same_maker_id.is_none())
}

pub(crate) fn reviewer_needed(policy: TaskIndependence) -> &'static str {
    match policy {
        TaskIndependence::Vendor => {
            "The task needs a reviewer from a different maker than every author."
        }
        _ => "The task needs a reviewer who did not write it.",
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    id: String,
    client: AccountClient,
    vendor: TaskVendor,
    updated_at: Millis,
}

/// The live accounts that the project allows, or all when it names none.
pub(crate) fn accounts(store: &Store, project: &str) -> Result<Vec<AccountRecord>, StoreError> {
    let allowed = store.project_accounts(project)?.allowed;
    let mut accounts = store.accounts()?;
    accounts.retain(|row| {
        allowed.is_empty() || (allowed.iter()).any(|entry| entry.account_id == row.account.id)
    });
    Ok(accounts)
}

/// The accounts that give another maker than the authors'. A step goes by the makers of the models
/// an account gives; without one the client's own maker counts.
fn candidates(
    store: &Store,
    task: &TaskRecord,
    authors: &[TaskVendor],
) -> Result<Vec<Candidate>, TaskFault> {
    let project = &task.summary.project_id;
    let accounts = accounts(store, project).map_err(crate::store::dispatch_journal::at!())?;
    let makers = if strictness::another_maker(store, task)? {
        strictness::by_account(store, project, &accounts)
    } else {
        (accounts.iter())
            .map(|row| [vendor(row.account.client, None)].into())
            .collect()
    };
    Ok((accounts.into_iter().zip(makers))
        .filter_map(|(row, makers)| {
            let vendor = (makers.into_iter())
                .find(|maker| *maker != TaskVendor::Unknown && !authors.contains(maker))?;
            Some(Candidate {
                id: row.account.id,
                client: row.account.client,
                vendor,
                updated_at: row.updated_at,
            })
        })
        .collect())
}

pub(crate) struct Pool {
    candidates: Vec<Candidate>,
    exclusions: Vec<TaskSameMakerPoolItem>,
    available: Vec<TaskVendor>,
    principal: Principal,
    fresh_ms: i64,
}

impl Pool {
    /// The accounts the read ruled out, for a case that looks at the read alone.
    #[cfg(test)]
    pub(crate) fn excluded(&self) -> &[TaskSameMakerPoolItem] {
        &self.exclusions
    }

    /// Account resolution may refresh an unknown limit gate. Call without the store lock.
    pub(crate) fn read(
        service: &Service,
        principal: &Principal,
        task: &TaskRecord,
        authors: &[TaskVendor],
    ) -> Result<Self, TaskFault> {
        let project = task.summary.project_id.as_str();
        let shared = service.store_handle().ok_or_else(internal)?;
        let mut observed = candidates(&shared.lock().expect("store poisoned"), task, authors)?;
        let mut exclusions = Vec::new();
        let mut available = Vec::new();
        for candidate in &mut observed {
            let args = ResolveArgs {
                client: candidate.client,
                account_id: Some(candidate.id.clone()),
                role_id: None,
                project_id: Some(project.into()),
            };
            let resolved = service.resolve_account(&args).and_then(|resolved| {
                let store = shared.lock().expect("store poisoned");
                crate::accounts::gate::refuse_held(&store, &candidate.id)?;
                Ok(resolved)
            });
            let state = match resolved {
                Ok(resolved) => {
                    let store = shared.lock().expect("store poisoned");
                    let row = store
                        .account(&candidate.id)
                        .map_err(|_| internal())?
                        .ok_or_else(|| chain::conflict("changed"))?;
                    if let Some(reason) = unmeasured_bound(&store, project, &row)? {
                        Some((reason, None))
                    } else if let Some(until) =
                        active_limit(resolved.account.limits.as_ref(), now())
                    {
                        Some((TaskSameMakerPoolItemReason::LimitReached, Some(until)))
                    } else if needs_approval(&store, principal, project, &row)? {
                        Some((TaskSameMakerPoolItemReason::NeedsApproval, None))
                    } else {
                        None
                    }
                }
                Err(refusal) => Some(account_refusal(refusal)?),
            };
            // The admission check itself can store a fresh limit reading.
            candidate.updated_at = shared
                .lock()
                .expect("store poisoned")
                .account(&candidate.id)
                .map_err(|_| internal())?
                .ok_or_else(|| chain::conflict("changed"))?
                .updated_at;
            if let Some((reason, until)) = state {
                exclusions.push(TaskSameMakerPoolItem {
                    account_id: candidate.id.clone(),
                    client: candidate.client,
                    vendor: candidate.vendor,
                    reason,
                    until,
                });
            } else if !available.contains(&candidate.vendor) {
                available.push(candidate.vendor);
            }
        }
        if observed != candidates(&shared.lock().expect("store poisoned"), task, authors)? {
            return Err(chain::conflict("changed"));
        }
        Ok(Self {
            candidates: observed,
            exclusions,
            available,
            principal: principal.clone(),
            fresh_ms: service.accounts.limits.fresh_ms,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn exception(
        &self,
        store: &Store,
        caller: &Caller,
        task: &TaskRecord,
        authors: &Authors<'_>,
        reviewer_vendors: Vec<TaskVendor>,
        why: &str,
        at: Millis,
    ) -> Result<TaskSameMaker, TaskFault> {
        if why.trim().is_empty() {
            return Err(invalid(
                "/args/why",
                "Give a reason for using the same maker",
            ));
        }
        let project = &task.summary.project_id;
        if self.candidates != candidates(store, task, &authors.vendors)? {
            return Err(chain::conflict("changed"));
        }
        if !self.available.is_empty() {
            return Err(refusal(
                TaskIndependence::Vendor,
                &reviewer_vendors,
                &authors.vendors,
                &self.available,
            ));
        }
        for exclusion in &self.exclusions {
            let row = store
                .account(&exclusion.account_id)
                .map_err(|_| internal())?
                .ok_or_else(|| chain::conflict("changed"))?;
            let current = match exclusion.reason {
                TaskSameMakerPoolItemReason::CeilingReached
                | TaskSameMakerPoolItemReason::CeilingUnknown
                | TaskSameMakerPoolItemReason::ShareReached
                | TaskSameMakerPoolItemReason::ShareUnknown
                | TaskSameMakerPoolItemReason::OverflowMaximumExceeded
                | TaskSameMakerPoolItemReason::OverflowMaximumUnknown
                | TaskSameMakerPoolItemReason::VendorLimitReached
                | TaskSameMakerPoolItemReason::VendorLimitUnknown => {
                    let refused = crate::accounts::gate::start_refusal(
                        store,
                        &row,
                        Some(project),
                        at,
                        self.fresh_ms,
                    )
                    .map_err(|_| internal())?
                    .map(account_refusal)
                    .transpose()?;
                    match refused {
                        Some(refused) => Some(refused),
                        None => {
                            unmeasured_bound(store, project, &row)?.map(|reason| (reason, None))
                        }
                    }
                }
                TaskSameMakerPoolItemReason::AccountHeld => {
                    crate::accounts::gate::refuse_held(store, &row.account.id)
                        .err()
                        .map(account_refusal)
                        .transpose()?
                }
                TaskSameMakerPoolItemReason::LimitReached => {
                    active_limit(row.account.limits.as_ref(), at)
                        .map(|until| (TaskSameMakerPoolItemReason::LimitReached, Some(until)))
                }
                TaskSameMakerPoolItemReason::NeedsApproval => {
                    needs_approval(store, &self.principal, project, &row)?
                        .then_some((exclusion.reason, None))
                }
                _ => Some((exclusion.reason, exclusion.until.clone())),
            };
            if current.as_ref().is_none_or(|(reason, until)| {
                *reason != exclusion.reason || until != &exclusion.until
            }) {
                return Err(chain::conflict("changed"));
            }
        }
        Ok(TaskSameMaker {
            id: Uuid::now_v7().to_string(),
            task_id: task.summary.id.clone(),
            reviewer_vendors,
            author_vendors: authors.vendors.clone(),
            pool: self.exclusions.clone(),
            why: why.into(),
            by: record::actor(caller)?,
            at: timestamp(at),
        })
    }
}

fn needs_approval(
    store: &Store,
    principal: &Principal,
    project: &str,
    account: &AccountRecord,
) -> Result<bool, TaskFault> {
    if matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
        return Ok(false);
    }
    Ok(!consent::launch_reasons(store, project, account)?.is_empty())
}

/// The project's limit on an account whose use cannot be measured. A start that a person asks for
/// passes it, but adehq takes no such account by itself, so it gives no other maker.
fn unmeasured_bound(
    store: &Store,
    project: &str,
    account: &AccountRecord,
) -> Result<Option<TaskSameMakerPoolItemReason>, TaskFault> {
    use crate::accounts::gate::{self, GateKind};
    if !gate::unmeasured(&account.account) {
        return Ok(None);
    }
    let bound = gate::project_limit(store, account, project)
        .map_err(crate::store::dispatch_journal::at!())?;
    Ok(bound.map(|kind| match kind {
        GateKind::OverflowMaximum => TaskSameMakerPoolItemReason::OverflowMaximumUnknown,
        _ => TaskSameMakerPoolItemReason::ShareUnknown,
    }))
}

fn active_limit(
    reading: Option<&crate::wire::accounts::AccountLimitReading>,
    at: i64,
) -> Option<String> {
    reading?
        .windows
        .iter()
        .filter(|window| window.reached)
        .filter_map(|window| window.resets_at.as_ref())
        .filter_map(|reset| parse_limit_timestamp(reset).map(|stamp| (stamp, reset)))
        .filter(|(stamp, _)| *stamp > at)
        .max_by_key(|(stamp, _)| *stamp)
        .map(|(_, reset)| reset.clone())
}

fn account_refusal(
    refusal: TaskFault,
) -> Result<(TaskSameMakerPoolItemReason, Option<String>), TaskFault> {
    use TaskSameMakerPoolItemReason::*;
    let reason = match refusal
        .details
        .get("reason")
        .and_then(serde_json::Value::as_str)
    {
        Some("home_missing") => HomeMissing,
        Some("home_changed") => HomeChanged,
        Some("own_home") => OwnHome,
        Some("signed_out") => SignedOut,
        Some("expired") => Expired,
        Some("client_not_installed") => ClientNotInstalled,
        Some("runtime_unavailable") => RuntimeUnavailable,
        Some("ceiling_reached") => CeilingReached,
        Some("ceiling_unknown") => CeilingUnknown,
        Some("share_reached") => ShareReached,
        Some("share_unknown") => ShareUnknown,
        Some("overflow_maximum_exceeded") => OverflowMaximumExceeded,
        Some("overflow_maximum_unknown") => OverflowMaximumUnknown,
        Some("vendor_limit_reached") => VendorLimitReached,
        Some("vendor_limit_unknown") => VendorLimitUnknown,
        Some("account_held") => AccountHeld,
        Some("key_missing") => KeyMissing,
        Some("key_locked") => KeyLocked,
        Some("key_rejected") => KeyRejected,
        // A key whose spending a restore or a replacement switched off reads as one reason here:
        // the pool has no wire value of its own for either.
        Some("key_spending_off" | "key_spending_restored" | "key_spending_replaced") => {
            KeySpendingOff
        }
        Some("key_removing") => KeyRemoving,
        Some("key_route") => KeyRoute,
        _ => return Err(refusal),
    };
    Ok((
        reason,
        refusal
            .details
            .get(if reason == AccountHeld {
                "until"
            } else {
                "resets_at"
            })
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    ))
}

#[cfg(test)]
mod tests;
