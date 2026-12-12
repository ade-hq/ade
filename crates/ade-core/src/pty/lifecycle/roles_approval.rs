use crate::{
    control::{
        approvals::{Checked, Request, Terms},
        consent,
    },
    wire::{
        accounts::ResolveArgs,
        control::{ControlApprovalReason, ControlSet},
    },
};

use super::{
    AccountBinding, AdapterRole, ErrorCode, Result, Service, Store, TerminalRecord, error,
    internal, json, not_found, store_failure,
};

/// The selection read by the planner is checked again under the store lock at admission.
pub(super) struct LaunchApproval {
    pub request: Request,
    pub selection: Option<ResolveArgs>,
    pub new_role: bool,
    pub prompt: Option<String>,
    pub checked: Option<Checked>,
}

impl LaunchApproval {
    pub(super) fn terms(
        &self,
        store: &Store,
        role: &AdapterRole,
        row: &TerminalRecord,
    ) -> Result<Terms> {
        let mut terms = self.request.role_terms(role);
        let subject = &mut terms.subject;
        subject.terms.client = Some(role.client);
        subject.terms.model = Some(role.model.clone());
        subject.terms.effort = Some(role.effort.clone());
        subject.terms.worktree_id.clone_from(&row.worktree_id);
        if let Some(worktree) = row
            .worktree_id
            .as_ref()
            .map(|id| store.worktree(id))
            .transpose()
            .map_err(store_failure)?
            .flatten()
        {
            subject.worktree_path = Some(worktree.path);
            subject.branch = worktree.branch;
        }
        if let Some(prompt) = &self.prompt {
            let mut characters = prompt.chars();
            subject.text = Some(characters.by_ref().take(2_000).collect());
            subject.text_truncated = Some(characters.next().is_some());
        }
        if self.new_role
            && matches!(
                subject.terms.set,
                Some(ControlSet::Pm | ControlSet::Lead | ControlSet::Duty)
            )
        {
            terms.reasons.push(ControlApprovalReason::StandingRole);
        }
        if let Some(selection) = &self.selection {
            let (id, _) = crate::accounts::select(store, selection)?;
            let account = store
                .account(&id)
                .map_err(store_failure)?
                .ok_or_else(|| not_found("account", &id))?;
            subject.account_label = Some(account.account.label.clone());
            subject.terms.account_id = Some(id);
            subject.terms.account_kind = Some(account.account.kind);
            subject.terms.overage = Some(account.account.overage);
            if let Some(reason) = consent::launch_reason(store, &role.project_id, &account)? {
                terms.reasons.push(reason);
            }
        }
        Ok(terms)
    }

    pub(super) fn require_planned_account(
        terms: &Terms,
        planned: Option<&AccountBinding>,
    ) -> Result<()> {
        if terms.subject.terms.account_id.as_deref()
            == planned.map(|account| account.account_id.as_str())
        {
            return Ok(());
        }
        Err(error(
            ErrorCode::Conflict,
            "Account selection changed during launch planning",
            true,
            json!({"state": "account_changed"}),
        ))
    }

    pub(super) fn recheck(
        &self,
        service: &Service,
        store: &Store,
        role: &AdapterRole,
        row: &TerminalRecord,
    ) -> Result<()> {
        let checked = self.checked.as_ref().ok_or_else(internal)?;
        checked.recheck(service, &self.terms(store, role, row)?)
    }
}
