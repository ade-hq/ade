use crate::{
    control::{
        approvals::{Checked, Request, Terms},
        consent,
    },
    strictness,
    tasks::vendors::vendor,
    wire::{
        accounts::ResolveArgs,
        control::{ControlApprovalReason, ControlSet},
        tasks::TaskRef,
    },
};

use super::super::managed_plan::route::PayerAsked;
use super::{
    AccountBinding, AdapterRole, AdapterSession, ErrorCode, Result, Service, State, Store,
    TerminalRecord, error, internal, json, not_found,
};

pub(in crate::pty::lifecycle) fn resume_source(
    store: &Store,
    row: &TerminalRecord,
    binding: &AdapterSession,
) -> Result<Option<String>> {
    // A crash after the target spawned can leave that generation on the tab's
    // row. The interrupted move kept the session on its source account.
    if row.state == State::Lost
        && let Some(moved) = store
            .moves_of(&row.id)
            .map_err(crate::store::dispatch_journal::at!())?
            .pop()
            .filter(|moved| {
                moved.generation.checked_add(1) == Some(row.generation)
                    && moved.client == binding.client
                    && binding.id.as_deref() == Some(moved.vendor_session_id.as_str())
                    && moved
                        .failure
                        .as_ref()
                        .is_some_and(|error| error.code == "interrupted")
            })
    {
        return Ok(Some(moved.from_account_id));
    }
    let account = |generation| {
        store
            .claude_account(&row.id, generation)
            .map_err(crate::store::dispatch_journal::at!())
            .map(|held| held.map(|held| held.account_id))
    };
    let source = store
        .conversation_generation(
            &row.id,
            row.generation,
            binding.client,
            binding.id.as_deref(),
        )
        .map_err(crate::store::dispatch_journal::at!())?;
    if let Some(account) = account(source)? {
        return Ok(Some(account));
    }
    // A start that was refused to a handover of the core's own holds no account: the session
    // stayed on the account of the generation that the handover left. A tab that has none for any
    // other reason has none on purpose.
    let Some(role) = store
        .role_id(&row.id)
        .map_err(crate::store::dispatch_journal::at!())?
    else {
        return Ok(None);
    };
    let Some(left) = store
        .left_by_a_move(&role, &row.id, row.generation, false)
        .map_err(crate::store::dispatch_journal::at!())?
    else {
        return Ok(None);
    };
    let same_session = store
        .claude_generation(&row.id, left)
        .map_err(crate::store::dispatch_journal::at!())?
        .is_some_and(|held| {
            held.binding.session.client == binding.client && held.binding.session.id == binding.id
        });
    if !same_session {
        return Ok(None);
    }
    account(left)
}

/// What a resume of the tab goes by, for the cases of it.
#[cfg(test)]
impl super::Manager {
    pub(crate) fn resume_source_of(&self, store: &Store, terminal: &str) -> Option<String> {
        let row = store.terminal(terminal).unwrap().unwrap();
        let role = store.role_id(terminal).unwrap().unwrap();
        let role = store.role(&role).unwrap().unwrap();
        let binding = super::verified_binding(&role).unwrap();
        resume_source(store, &row, binding).unwrap()
    }
}

/// The selection read by the planner is checked again under the store lock at admission.
#[derive(Clone)]
pub(in crate::pty::lifecycle) struct LaunchApproval {
    pub request: Request,
    pub principal: crate::wire::common::Principal,
    pub op: String,
    pub sandbox_override: Option<crate::wire::agents::SandboxMode>,
    pub selection: Option<ResolveArgs>,
    /// The session that goes on: Codex keeps the provider that it was begun with.
    pub session: Option<String>,
    pub payer: PayerAsked,
    /// Nobody named the account of the selection, and no session goes on there.
    pub unnamed: bool,
    pub new_role: bool,
    pub managed: bool,
    pub prompt: Option<String>,
    /// The review that starts under an exception for the same maker, and why.
    pub same_maker: Option<(String, String)>,
    pub checked: Option<Checked>,
}

impl LaunchApproval {
    pub(in crate::pty::lifecycle) fn sandbox(
        &self,
        store: &Store,
        role: &AdapterRole,
    ) -> Result<crate::wire::agents::SandboxPreference> {
        let saved = store
            .role_record(&role.id, false)
            .map_err(crate::store::dispatch_journal::at!())?;
        crate::ipc::control::grants::sandbox_preference(
            store,
            &self.principal,
            &self.op,
            saved.as_ref().unwrap_or(role),
            self.sandbox_override,
        )
    }

    pub(in crate::pty::lifecycle) fn terms(
        &self,
        service: &Service,
        store: &Store,
        role: &AdapterRole,
        row: &TerminalRecord,
    ) -> Result<Terms> {
        let mut terms = self.request.role_terms(role);
        let subject = &mut terms.subject;
        let sandbox = self.sandbox(store, role)?;
        subject.terms.sandbox = Some(sandbox.mode);
        subject.terms.sandbox_by = sandbox.by;
        subject.terms.client = Some(role.client);
        subject.terms.managed = self.managed.then_some(true);
        subject.terms.model = Some(role.model.clone());
        subject.terms.effort = Some(role.effort.clone());
        subject.terms.worktree_id.clone_from(&row.worktree_id);
        if let Some(worktree) = row
            .worktree_id
            .as_ref()
            .map(|id| store.worktree(id))
            .transpose()
            .map_err(crate::store::dispatch_journal::at!())?
            .flatten()
        {
            subject.worktree_path = Some(worktree.path);
            subject.branch = worktree.branch;
        }
        if let Some(prompt) = &self.prompt {
            let mut characters = prompt.chars();
            subject.text = Some(characters.by_ref().take(2_000).collect());
            if !self.request.promotes_role() {
                subject.text_truncated = Some(characters.next().is_some());
            }
        }
        if self.request.promotes_role()
            || (self.new_role
                && matches!(
                    subject.terms.set,
                    Some(ControlSet::Pm | ControlSet::Lead | ControlSet::Duty)
                ))
        {
            terms.reasons.push(ControlApprovalReason::StandingRole);
        }
        if let Some((task_id, why)) = &self.same_maker {
            let reference = TaskRef::Id {
                task_id: task_id.clone(),
            };
            let task = store
                .task(&reference)
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(|| not_found("task", task_id))?;
            let maker = vendor(role.client, role.model.as_deref());
            if let Some(asked) = strictness::same_maker(store, &task, &[maker], why)? {
                subject.same_maker = Some(asked);
                terms.reasons.push(ControlApprovalReason::Strictness);
            }
        }
        if let Some(local) = &role.local {
            let mut choice = local.clone();
            // The first start gets a fresh history ID on each attempt. Approval covers the destination.
            choice.id = None;
            choice.context = None;
            subject.terms.local = Some(choice);
            terms.reasons.push(ControlApprovalReason::LocalServer);
        }
        if let Some(selection) = &self.selection {
            let (id, _) = crate::accounts::select(store, selection)?;
            // The person's choice for this very role names it, also where no plan reads it.
            let unnamed = self.unnamed
                && store
                    .role_choice(&role.id)
                    .map_err(crate::store::dispatch_journal::at!())?
                    .is_none_or(|(client, chosen)| client != role.client || chosen != id);
            let account = store
                .account(&id)
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(|| not_found("account", &id))?;
            subject.account_label = Some(account.account.label.clone());
            subject.terms.account_id = Some(id);
            subject.terms.account_kind = Some(account.account.kind);
            subject.terms.overage = Some(account.account.overage);
            let mut reasons = consent::launch_reasons(store, &role.project_id, &account)?;
            // What is stored does not say it yet: the client has named a key, or the settings do.
            if !reasons.contains(&ControlApprovalReason::ApiAccount) {
                let cwd = row.cwd_canonical.as_path();
                let elsewhere =
                    super::moves::paid_elsewhere(service, &account, self.session.as_deref(), cwd)
                        .or_else(|| self.payer.paid_elsewhere(service));
                match elsewhere {
                    None => {}
                    Some(named) if named.is_key() => {
                        reasons = vec![ControlApprovalReason::ApiAccount];
                    }
                    named => {
                        subject.terms.paid_elsewhere = named;
                        reasons.push(ControlApprovalReason::PayerUnknown);
                    }
                }
            }
            // Neither an answer on extra charges nor the project's consent to them says whose
            // subscription pays, so the person is asked at each such start (accounts.md 3.4). The
            // reason stands beside `overage_account` too: a consent that comes while the request
            // waits takes that one away, and this one is not new then (control.md 5.2).
            if unnamed
                && !role.client.definition().capabilities.payer_shown
                && !reasons.iter().any(|reason| {
                    matches!(
                        reason,
                        ControlApprovalReason::ApiAccount | ControlApprovalReason::PayerUnknown
                    )
                })
            {
                reasons.push(ControlApprovalReason::PayerUnknown);
            }
            terms.reasons.extend(reasons);
        }
        Ok(terms)
    }

    /// A start that nobody may be asked for goes nowhere when its terms hold a reason to ask.
    /// The check publishes the card itself, so this comes before it.
    pub(super) fn refuse_asking(terms: &Terms) -> Result<()> {
        if terms.reasons.is_empty() {
            return Ok(());
        }
        Err(error(
            ErrorCode::AccountUnusable,
            "A start on this account would need a person's approval",
            false,
            json!({"account_id": terms.subject.terms.account_id, "reason": "approval_needed"}),
        ))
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

    pub(in crate::pty::lifecycle) fn recheck(
        &self,
        service: &Service,
        store: &Store,
        role: &AdapterRole,
        row: &TerminalRecord,
    ) -> Result<()> {
        let checked = self.checked.as_ref().ok_or_else(internal)?;
        checked.recheck(service, &self.terms(service, store, role, row)?)
    }
}
