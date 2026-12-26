//! The settings editor uses the same stored plan and gate projection as launches.

use crate::{
    pty::lifecycle::managed_plan,
    store::account_plan::{AccountPlan, ProjectAccountPlan},
    wire::accounts::{
        AccountPlanLimits, AccountPlanPreviewArgs, AccountPlanSetArgs, AccountPlanUnavailable,
    },
};

use super::*;

impl Service {
    pub(crate) fn account_plan_editor(
        &self,
        store: &Store,
        project_id: Option<&str>,
    ) -> Result<JsonObject> {
        let Some(project) = project_id else {
            let saved = store.default_account_plan().map_err(store_error)?;
            return Ok(object(json!({
                "revision": saved.revision, "mode": "template", "plan": saved.plan,
                "roles": [], "limits": []
            })));
        };
        validate_project(store, project)?;
        let saved = store.project_account_plan(project).map_err(store_error)?;
        self.project_plan_editor(store, project, &saved)
    }

    fn project_plan_editor(
        &self,
        store: &Store,
        project: &str,
        saved: &ProjectAccountPlan,
    ) -> Result<JsonObject> {
        let plan = saved.adoption_draft();
        let limits = self.editor_plan_limits(store, project, &plan)?;
        let roles: Vec<_> = store
            .roles(Some(project), false)
            .map_err(store_error)?
            .into_iter()
            .map(|role| json!({"id": role.id, "title": role.shown_title()}))
            .collect();
        Ok(object(json!({
            "revision": saved.revision, "mode": saved.mode, "plan": plan,
            "roles": roles, "limits": limits
        })))
    }

    pub(crate) fn editor_plan_limits(
        &self,
        store: &Store,
        project: &str,
        plan: &AccountPlan,
    ) -> Result<Vec<AccountPlanLimits>> {
        let at = now();
        gate::managed::entries(plan)
            .map(
                |(id, entry)| match store.account(id).map_err(store_error)? {
                    Some(row) => gate::managed::project(
                        store,
                        &row,
                        project,
                        entry,
                        at,
                        self.accounts.limits.fresh_ms,
                    )
                    .map_err(store_error),
                    None => Ok(AccountPlanLimits {
                        account_id: id.into(),
                        gates: Vec::new(),
                        unavailable: Some(AccountPlanUnavailable::Removed),
                    }),
                },
            )
            .collect()
    }

    pub(crate) fn save_account_plan(
        &self,
        store: &mut Store,
        principal: &Principal,
        args: &AccountPlanSetArgs,
    ) -> Result<JsonObject> {
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        if args
            .plan
            .as_ref()
            .is_some_and(|plan| plan.allowed.is_empty() && plan.overflow.is_empty())
        {
            return Err(empty_plan_error());
        }
        let Some(project) = args.project_id.as_deref() else {
            let saved = store
                .set_default_account_plan(args.revision, args.plan.clone())
                .map_err(plan_error)?;
            return Ok(object(json!({
                "revision": saved.revision, "mode": "template", "plan": saved.plan,
                "roles": [], "limits": []
            })));
        };
        validate_project(store, project)?;
        let plan = args
            .plan
            .clone()
            .ok_or_else(|| invalid("/args/plan", "required"))?;
        let saved = store
            .replace_account_plan(project, args.revision, plan)
            .map_err(plan_error)?;
        if saved.revision != args.revision {
            crate::supervisor::duty::look_again_waiting(store, |_, episode| {
                episode.project_id == project
            })
            .map_err(store_error)?;
            let settings = store.project_accounts(project).map_err(store_error)?;
            self.hub
                .publish(SubscriptionData::AccountProjectUpdated { settings }, None);
        }
        self.project_plan_editor(store, project, &saved)
    }

    pub(crate) fn account_plan_preview(
        &self,
        db: &Arc<Mutex<Store>>,
        args: &AccountPlanPreviewArgs,
    ) -> Result<JsonObject> {
        managed_plan::preview(self, db, args)
    }
}

fn plan_error(cause: StoreError) -> Error<ErrorCode> {
    match cause {
        StoreError::AccountPlanConflict { revision } => error(
            ErrorCode::Conflict,
            "The account plan was changed in another settings view",
            true,
            json!({"reason": "account_plan_changed", "revision": revision}),
        ),
        StoreError::AccountPlanEmpty => empty_plan_error(),
        StoreError::InvalidData(reason) => invalid("/args/plan", reason),
        other => store_error(other),
    }
}

fn empty_plan_error() -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Add an account to save the plan.",
        false,
        json!({"pointer": "/args/plan", "reason": "account_plan_empty"}),
    )
}
