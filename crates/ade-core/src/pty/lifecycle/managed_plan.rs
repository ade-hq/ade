//! Prepare the native picker's inputs for an account-plan launch.

use std::{collections::BTreeSet, path::Path};

use crate::accounts::moves::BillingCheck;
use crate::{
    pick::{self, Candidate, Decision, Effort, Inputs, Kind, Profile, Selection, Snapshot},
    store::{
        AccountRecord,
        account_plan::{AccountPlanSource, EffectiveAccountPlan},
    },
    wire::{
        accounts::{AccountClient, AccountModelOption, LimitVerdict, ResolveArgs},
        agents::AdapterRole,
        control::ControlSet,
    },
};

use super::{
    ErrorCode, Result, Service, SharedStore, Store, error, json,
    moves::{billing_environment, pin_billing_route},
    now, store_failure,
};

pub(super) fn read(store: &Store, project: &str) -> Result<Option<EffectiveAccountPlan>> {
    let plan = store
        .effective_account_plan(project)
        .map_err(store_failure)?;
    Ok((plan.source != AccountPlanSource::Legacy).then_some(plan))
}

pub(super) fn source_blocked(
    service: &Service,
    store: &Store,
    project: &str,
    account: &str,
) -> Result<bool> {
    use crate::accounts::gate;
    let Some(plan) = read(store, project)?.filter(|plan| plan.plan.auto_move) else {
        return Ok(false);
    };
    let Some(row) = store.account(account).map_err(store_failure)? else {
        return Ok(true);
    };
    if gate::managed::entry(&plan.plan, account).is_none() {
        return Ok(true);
    }
    Ok(gate::stopping(
        gate::checks(
            store,
            &row,
            Some(project),
            now(),
            service.accounts.limits.fresh_ms,
        )
        .map_err(store_failure)?,
    )
    .is_some())
}

pub(super) fn kind(role: &AdapterRole) -> Kind {
    if role.standing.is_some()
        || role.control.as_ref().is_some_and(|control| {
            matches!(
                control.set,
                ControlSet::Pm | ControlSet::Lead | ControlSet::Duty
            )
        })
    {
        Kind::Standing
    } else {
        Kind::Implementation
    }
}

pub(super) fn task_kind(kind: crate::wire::tasks::TaskKind) -> Kind {
    use crate::wire::tasks::TaskKind;
    match kind {
        TaskKind::Implementation => Kind::Implementation,
        TaskKind::Critical => Kind::Critical,
        TaskKind::Design => Kind::Design,
        TaskKind::Research => Kind::Research,
        TaskKind::Routine => Kind::Routine,
    }
}

pub(super) fn effort(name: &str) -> Option<Effort> {
    Effort::ALL.into_iter().find(|effort| effort.name() == name)
}

struct AccountModels {
    id: String,
    models: Vec<AccountModelOption>,
    efforts: Vec<Effort>,
}

struct Criteria {
    plan: EffectiveAccountPlan,
    request: pick::Request,
    inputs: Inputs,
    models: Vec<AccountModels>,
    excluded: BTreeSet<String>,
}

pub(super) struct Pick {
    pub(super) selected: Selection,
    criteria: Criteria,
    policy: pick::Revision,
}

impl Criteria {
    fn account_blocker(&self, candidate: &Candidate) -> Option<&'static str> {
        let id = candidate.account_id.as_deref()?;
        if self.excluded.contains(id) {
            return Some("source_account");
        }
        let account = self.models.iter().find(|account| account.id == id)?;
        let Some(model) = account
            .models
            .iter()
            .find(|model| model.id == candidate.tuple.model)
        else {
            return Some("account_model_unavailable");
        };
        if let Some(level) = candidate.launch_effort
            && !model.efforts.as_ref().map_or_else(
                || account.efforts.contains(&level),
                |efforts| efforts.iter().any(|value| value == level.name()),
            )
        {
            return Some("account_effort_unavailable");
        }
        None
    }

    fn evaluate(
        &self,
        store: &Store,
        policy: &pick::ActivePolicy,
        admitted_at: Option<i64>,
        own_account: Option<&str>,
    ) -> Result<Decision> {
        let mut inputs = self.inputs.clone();
        inputs.at = now();
        let mut snapshot = Snapshot::read(store, inputs).map_err(store_failure)?;
        if let Some(at) = admitted_at
            && let Some(account) = snapshot
                .accounts
                .iter_mut()
                .find(|row| Some(row.id.as_str()) == own_account)
            && let Some(index) = account
                .starts
                .iter()
                .position(|start| start.pending && start.at == at)
        {
            // The evaluator already counted room for this start at admission.
            account.starts.remove(index);
        }
        Ok(pick::evaluate_with_account_check(
            policy,
            &self.request,
            &snapshot,
            &|candidate| self.account_blocker(candidate),
        ))
    }
}

impl Pick {
    pub(super) fn plan(&self) -> &EffectiveAccountPlan {
        &self.criteria.plan
    }

    pub(super) fn exclude_selected(&self) -> BTreeSet<String> {
        let mut excluded = self.criteria.excluded.clone();
        excluded.insert(self.selected.account_id.clone());
        excluded
    }

    pub(super) fn apply(&self, role: &mut AdapterRole) {
        role.client = self.selected.tuple.client;
        role.model = Some(self.selected.tuple.model.clone());
        role.effort = self
            .selected
            .launch_effort
            .map(|effort| effort.name().into());
    }

    pub(super) fn recheck(
        &self,
        service: &Service,
        store: &Store,
        admitted_at: Option<i64>,
    ) -> Result<AccountRecord> {
        let project = &self.criteria.request.project_id;
        if read(store, project)?.as_ref() != Some(&self.criteria.plan) {
            return Err(changed());
        }
        let policy = load(service, store)?;
        if policy.revision() != &self.policy {
            return Err(changed());
        }
        let decision =
            self.criteria
                .evaluate(store, &policy, admitted_at, Some(&self.selected.account_id))?;
        match decision.outcome {
            pick::Outcome::Selected(selection) if selection == self.selected => store
                .account(&selection.account_id)
                .map_err(store_failure)?
                .ok_or_else(changed),
            pick::Outcome::Selected(_) => Err(changed()),
            pick::Outcome::Refused { .. } => Err(no_room(&decision)),
        }
    }

    pub(super) fn pin(
        &self,
        service: &Service,
        account: &AccountRecord,
        launch: &mut crate::claude::LaunchPlan,
    ) -> Result<()> {
        let uses_openai = account.account.client == AccountClient::Codex
            && launch.generation.previous.as_ref().is_none_or(|binding| {
                binding.id.as_deref().is_some_and(|id| {
                    crate::accounts::billing_route::codex_saved_openai(service, id)
                })
            });
        if pin_billing_route(service, account, launch, uses_openai) {
            Ok(())
        } else {
            Err(billing_unverified(&self.selected.account_id))
        }
    }

    pub(super) fn check_billing(
        &self,
        service: &Service,
        row: &AccountRecord,
        spec: &ade_platform::LaunchSpec,
    ) -> Result<()> {
        if service.move_billing_verified(
            row,
            &spec.cwd,
            BillingCheck {
                env: &spec.env,
                // The launch pins OpenAI and checks the saved provider for a resume.
                codex_openai_thread: row.account.client == AccountClient::Codex,
            },
        ) {
            Ok(())
        } else {
            Err(billing_unverified(&self.selected.account_id))
        }
    }
}

pub(super) fn successor(
    role: &AdapterRole,
    kind: Kind,
    account_id: &str,
    at_limit: bool,
) -> pick::Request {
    let needs = BTreeSet::new();
    let intent = match role.model.as_ref() {
        Some(model) if at_limit => pick::Intent::Retry(
            pick::Prior {
                kind,
                risk: if kind == Kind::Critical {
                    pick::Risk::High
                } else {
                    pick::Risk::Medium
                },
                needs: needs.clone(),
                tuple: pick::Tuple {
                    client: role.client,
                    model: model.clone(),
                    effort: role.effort.as_deref().and_then(effort),
                },
                tier: None,
                account_id: account_id.into(),
                session_verified: role
                    .session
                    .as_ref()
                    .is_some_and(|session| session.resumable),
            },
            pick::Failure::Limit,
        ),
        _ => pick::Intent::New {
            unbound_worker: false,
        },
    };
    pick::Request {
        project_id: role.project_id.clone(),
        kind,
        risk: None,
        needs,
        image_attachments: false,
        intent,
        limit_stops: Vec::new(),
    }
}

pub(super) fn active_route(
    db: &SharedStore,
    role: &AdapterRole,
) -> Result<(Kind, Option<pick::ReviewInput>)> {
    use crate::wire::tasks::{
        TaskAssignmentState, TaskHolder, TaskPurpose, TaskSubject, TaskSubjectRef,
    };
    let store = db.lock().expect("store poisoned");
    let reviewer = TaskHolder::Role {
        role_id: role.id.clone(),
    };
    let default_kind = kind(role);
    let mut work_kind = None;
    let mut review = None;
    for task_id in store.task_open_for_role(&role.id).map_err(store_failure)? {
        for assignment in store.task_assignments(&task_id).map_err(store_failure)? {
            if assignment.state != TaskAssignmentState::Open || assignment.holder != reviewer {
                continue;
            }
            if assignment.purpose == TaskPurpose::Work
                && work_kind.is_none()
                && default_kind != Kind::Standing
            {
                work_kind = store
                    .task(&crate::wire::tasks::TaskRef::Id {
                        task_id: task_id.clone(),
                    })
                    .map_err(store_failure)?
                    .map(|task| task_kind(task.summary.kind));
            }
            if assignment.purpose != TaskPurpose::Review {
                continue;
            }
            let subject = match assignment.subject {
                Some(TaskSubject::Commit { head, .. }) => Some(TaskSubjectRef::Commit { head }),
                Some(TaskSubject::Report { report_id, .. }) => {
                    Some(TaskSubjectRef::Report { report_id })
                }
                None => None,
            };
            if let Some(subject) = subject.filter(|_| review.is_none()) {
                review = Some(pick::ReviewInput {
                    task_id: task_id.clone(),
                    reviewer: reviewer.clone(),
                    subject,
                    same_maker: None,
                    excluded_makers: Vec::new(),
                });
            } else {
                return Err(error(
                    ErrorCode::NoAccount,
                    "The active review subject is ambiguous",
                    false,
                    json!({"reason": "review_subject_required"}),
                ));
            }
        }
    }
    let selected_kind = if review.is_some() {
        Kind::Review
    } else {
        work_kind.unwrap_or(default_kind)
    };
    Ok((selected_kind, review))
}

pub(super) fn move_skips(
    error: &super::Failure,
    excluded: &BTreeSet<String>,
    skipped: &mut Vec<crate::wire::accounts::AccountMoveSkip>,
) {
    use crate::wire::accounts::MoveSkipReason;
    let Some(items) = error
        .details
        .get("candidates")
        .and_then(serde_json::Value::as_array)
    else {
        return;
    };
    let mut seen = excluded.clone();
    for item in items {
        let Some(id) = item["account_id"]
            .as_str()
            .filter(|id| seen.insert((*id).into()))
        else {
            continue;
        };
        let first = item["reasons"]
            .as_array()
            .and_then(|reasons| reasons.first())
            .and_then(serde_json::Value::as_str);
        let reason = match first {
            Some("metered") => MoveSkipReason::Metered,
            Some("home_missing") => MoveSkipReason::Home,
            Some("signed_out" | "expired") => MoveSkipReason::SignedOut,
            Some("billing_unverified") => MoveSkipReason::BillingRouteUnknown,
            Some(
                "vendor_limit_reached"
                | "share_reached"
                | "ceiling_reached"
                | "overflow_maximum_exceeded",
            ) => MoveSkipReason::ReadingFull,
            Some(
                "vendor_limit_unknown"
                | "share_unknown"
                | "ceiling_unknown"
                | "overflow_maximum_unknown",
            ) => MoveSkipReason::ReadingUnknown,
            _ => MoveSkipReason::Unavailable,
        };
        skipped.push(crate::wire::accounts::AccountMoveSkip {
            account_id: id.into(),
            reason,
        });
    }
}

pub(super) fn choose(
    service: &Service,
    db: &SharedStore,
    plan: EffectiveAccountPlan,
    request: pick::Request,
    review: Option<pick::ReviewInput>,
    cwd: &Path,
    excluded: BTreeSet<String>,
) -> Result<Pick> {
    let (policy, accounts) = {
        let store = db.lock().expect("store poisoned");
        let policy = load(service, &store)?;
        let mut accounts = Vec::new();
        for (id, _) in crate::accounts::gate::managed::entries(&plan.plan) {
            if !excluded.contains(id)
                && let Some(account) = store.account(id).map_err(store_failure)?
            {
                accounts.push(account);
            }
        }
        (policy, accounts)
    };
    let mut profiles = Vec::<Profile>::new();
    let mut models = Vec::new();
    let mut billing_verified = BTreeSet::new();
    let refresh_until = std::time::Instant::now() + service.accounts.vendor_timeout;
    for row in accounts {
        let client = row.account.client;
        let args = ResolveArgs {
            client,
            account_id: Some(row.account.id.clone()),
            role_id: None,
            project_id: Some(request.project_id.clone()),
        };
        let Ok(catalogue) = service.read_model_catalog(&args) else {
            continue;
        };
        let installed = service.resolve_account_gated(&args, false, false).is_ok();
        let efforts: Vec<_> = catalogue
            .efforts
            .iter()
            .filter_map(|name| effort(name))
            .collect();
        for model in &catalogue.models {
            let levels = model.efforts.as_ref().map_or_else(
                || efforts.clone(),
                |names| names.iter().filter_map(|name| effort(name)).collect(),
            );
            let profile = profiles
                .iter_mut()
                .find(|profile| profile.client == client && profile.model == model.id);
            if let Some(profile) = profile {
                profile.installed |= installed;
                profile.efforts.extend(levels);
                profile.efforts.sort_unstable();
                profile.efforts.dedup();
            } else {
                let resumable = matches!(
                    client,
                    AccountClient::ClaudeCode | AccountClient::Codex | AccountClient::QwenCode
                );
                profiles.push(Profile {
                    client,
                    model: model.id.clone(),
                    installed,
                    capabilities: resumable
                        .then_some(pick::Need::Resume)
                        .into_iter()
                        .collect(),
                    efforts: levels,
                    moves_session: resumable,
                });
            }
        }
        if installed {
            let env = billing_environment(service, client)?;
            let billing = BillingCheck {
                env: &env,
                // A fresh Codex launch pins the built-in provider. A resume checks
                // its saved provider when the exact launch is prepared.
                codex_openai_thread: client == AccountClient::Codex,
            };
            let verified = if client == AccountClient::Codex {
                service.recovery_route(&row, cwd, billing).is_ok()
            } else {
                service.move_billing_verified(&row, cwd, billing)
            };
            if verified {
                billing_verified.insert(row.account.id.clone());
                if client.definition().capabilities.limit_probe.is_some()
                    && service.recovery_verdict(&row) == LimitVerdict::Unknown
                    && std::time::Instant::now() < refresh_until
                {
                    let _ = service.read_account_limits(&row.account.id);
                }
            }
        }
        models.push(AccountModels {
            id: row.account.id,
            models: catalogue.models,
            efforts,
        });
    }
    let criteria = Criteria {
        plan,
        inputs: Inputs {
            project_id: request.project_id.clone(),
            at: now(),
            room_percent: service.accounts.limits.room_percent,
            fresh_ms: service.accounts.limits.fresh_ms,
            profiles,
            billing_verified,
            holds: Vec::new(),
            capacity_blocks: Vec::new(),
            review,
        },
        request,
        models,
        excluded,
    };
    let store = db.lock().expect("store poisoned");
    if read(&store, &criteria.request.project_id)?.as_ref() != Some(&criteria.plan) {
        return Err(changed());
    }
    let decision = criteria.evaluate(&store, &policy, None, None)?;
    match decision.outcome {
        pick::Outcome::Selected(selected) => Ok(Pick {
            selected,
            criteria,
            policy: decision.policy,
        }),
        pick::Outcome::Refused { .. } => Err(no_room(&decision)),
    }
}

fn billing_unverified(account: &str) -> super::Failure {
    error(
        ErrorCode::AccountUnusable,
        "The selected account's subscription route could not be verified",
        true,
        json!({"reason": "billing_unverified", "account_id": account}),
    )
}

fn load(service: &Service, store: &Store) -> Result<pick::ActivePolicy> {
    pick::load(&service.platform.paths.dirs().config, store).map_err(|cause| error(
        ErrorCode::Conflict,
        "The account pick policy is invalid",
        false,
        json!({"reason": pick::PolicyError::CODE, "pointer": cause.pointer, "problem": cause.reason}),
    ))
}

fn changed() -> super::Failure {
    error(
        ErrorCode::Conflict,
        "The account pick changed before launch",
        true,
        json!({"reason": "pick_state_changed"}),
    )
}

fn no_room(decision: &Decision) -> super::Failure {
    let pick::Outcome::Refused { code, retry_at } = decision.outcome else {
        return changed();
    };
    let reasons: Vec<_> = decision
        .candidates
        .iter()
        .map(|item| {
            json!({
                "account_id": item.account_id,
                "client": item.tuple.client,
                "model": item.tuple.model,
                "effort": item.effort,
                "reasons": item.blockers.iter().map(|blocker| blocker.reason).collect::<Vec<_>>(),
            })
        })
        .collect();
    error(
        ErrorCode::NoAccount,
        "The project account plan has no eligible launch",
        true,
        json!({"reason": code, "retry_at": retry_at.map(crate::supervisor::timestamp), "candidates": reasons}),
    )
}
