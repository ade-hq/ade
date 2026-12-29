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
        let claude_copy_accounts = store
            .claude_copy_accounts(project, &plan)
            .map_err(store_error)?;
        let limits = self.editor_plan_limits(store, project, &plan)?;
        let roles = store.roles(Some(project), false).map_err(store_error)?;
        let mut participants = claude_copy_accounts.eligible.clone();
        for role in &roles {
            if role.client == AccountClient::ClaudeCode
                && let Some(id) = &role.terminal_id
                && let Some(terminal) = store.terminal(id).map_err(store_error)?
                && let Some(binding) = store
                    .claude_account(id, terminal.generation)
                    .map_err(store_error)?
                && !participants.contains(&binding.account_id)
            {
                participants.push(binding.account_id);
            }
        }
        let asks = participants.len() > 1
            && self
                .accounts
                .proofs
                .same_copy_organization(store, &participants)
                != Some(true);
        let roles: Vec<_> = roles
            .into_iter()
            .map(|role| json!({"id": role.id, "title": role.shown_title()}))
            .collect();
        Ok(object(json!({
            "revision": saved.revision, "mode": saved.mode, "plan": plan,
            "roles": roles, "limits": limits, "claude_copy_accounts": {
                "eligible": claude_copy_accounts.eligible, "approved": claude_copy_accounts.approved,
                "ask": asks
            }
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
        (knows_all, knows_limit_policy): (bool, bool),
    ) -> Result<JsonObject> {
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        // A window that was open before the update shows all accounts as the list of now. Saving
        // that would leave out every account connected later, and nobody asked for it.
        if !knows_all
            && args
                .plan
                .as_ref()
                .is_some_and(|plan| plan.accounts.is_none())
            && works_on_all(store, args.project_id.as_deref())?
        {
            return Err(error(
                ErrorCode::InvalidArgument,
                "All connected accounts are chosen here. Restart adehq or reload the page to change it.",
                false,
                json!({"pointer": "/args/plan", "reason": "account_plan_all"}),
            ));
        }
        // All accounts are written with both lists empty.
        if args.plan.as_ref().is_some_and(|plan| {
            plan.accounts.is_none() && plan.allowed.is_empty() && plan.overflow.is_empty()
        }) {
            return Err(empty_plan_error());
        }
        let Some(project) = args.project_id.as_deref() else {
            if args.claude_copy_accounts.is_some() {
                return Err(invalid("/args/claude_copy_accounts", "requires a project"));
            }
            let saved = store
                .set_default_account_plan(args.revision, args.plan.clone())
                .map_err(plan_error)?;
            return Ok(object(json!({
                "revision": saved.revision, "mode": "template", "plan": saved.plan,
                "roles": [], "limits": []
            })));
        };
        validate_project(store, project)?;
        if args.plan.is_none() && args.claude_copy_accounts.is_none() {
            return Err(invalid("/args/plan", "required"));
        }
        let current = store.project_account_plan(project).map_err(store_error)?;
        let changes_action = args
            .plan
            .as_ref()
            .is_some_and(|plan| plan.auto_move != current.plan.auto_move);
        if knows_limit_policy && current.revision == args.revision && changes_action {
            return Err(super::limit_policy::legacy_switch("/args/plan/auto_move"));
        }
        let saved = store
            .replace_account_plan_with_copy_accounts(
                project,
                args.revision,
                args.plan.clone(),
                args.claude_copy_accounts.as_deref(),
            )
            .map_err(plan_error)?;
        if saved.revision != args.revision {
            if changes_action {
                let policy = store.limit_policy(Some(project)).map_err(store_error)?;
                self.limit_policy_changed(store, Some(project), &policy, &[project]);
            } else {
                crate::supervisor::duty::look_again_waiting(store, |_, episode| {
                    episode.project_id == project
                })
                .map_err(store_error)?;
            }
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

fn works_on_all(store: &Store, project: Option<&str>) -> Result<bool> {
    let plan = match project {
        Some(project) => {
            validate_project(store, project)?;
            Some(
                store
                    .project_account_plan(project)
                    .map_err(store_error)?
                    .plan,
            )
        }
        None => store.default_account_plan().map_err(store_error)?.plan,
    };
    Ok(plan.is_some_and(|plan| plan.accounts.is_some()))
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
