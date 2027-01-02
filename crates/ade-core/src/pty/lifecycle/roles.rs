//! Role operations own the tab identity. The terminal lifecycle owns its process.

mod adoption;
pub(in crate::pty) mod codex_task_start;
mod dialogue_mode;
#[cfg(test)]
mod introduction_tests;
pub(in crate::pty) mod late_mail;
#[cfg(test)]
mod launchers_in_use_tests;
#[cfg(test)]
mod lease_tests;
mod order;
pub(super) mod person_stop;
mod promotion;
pub(in crate::pty) mod read_mail;
pub(crate) mod recovery;
pub(crate) mod window_close;

use ade_platform::{HostOs, Platform};
use serde_json::Value;
use std::sync::MutexGuard;

use crate::accounts::billing_route::{self, AntigravityRefusal};
use crate::agents::opencode::local;
use crate::control::approvals::{Checked, Request as ApprovalRequest};
#[path = "roles_approval.rs"]
pub(super) mod roles_approval;
pub(in crate::pty) use order::First;
pub(super) use order::{Basis, changed_while_asked};
use roles_approval::{LaunchApproval, resume_source};

use crate::{
    accounts::{
        gate::{self, Gates, start_bound::StartBound},
        unknown_limit,
    },
    agents::{
        antigravity,
        codex::resume_rights::ResumeRights,
        continuation,
        opencode::server::Refusal,
        refused::Refused,
        role_profile::{Audience, DOCUMENT_LANGUAGE_MAIL_PREFIX, check_permission},
        standing::Line,
    },
    claude::{LaunchAccount, LaunchRequest, Transcript, managed_package},
    notifications::{Language, client_name},
    projects::sandbox,
    store::{AccountRecord, EpisodeState, HistoryRow, ProjectRecord, tasks::NewMail},
    strictness,
    supervisor::timestamp,
    wire::{
        accounts::{
            AccountBinding, AccountGateStop, AccountKind, PaidElsewhere, ResolveArgs, ResolvedBy,
            parse_limit_timestamp,
        },
        agents::{
            AccountClient, AdapterAgentMode, AdapterCwd, AdapterRole, AdapterRoleState,
            AdapterSession, AdapterSessionMode, AdapterState, AdapterVerification, AnswerLanguage,
            ApplyPermissionDefaultArgs, ApplyPermissionDefaultResult, ConfirmFullLimit,
            RecoveryCause, RecoveryHistoryKind, RecoverySource, RelaunchArgs, RolePermission,
            RoleProfile, RoleProfileInput, SandboxMode, SetProfileArgs, SetSandboxArgs, StartArgs,
            StopArgs, UnreadDispatchAfterReset,
        },
        common::{CoreState, Principal, PrincipalKind},
        control::{ControlKeep, ControlRole, ControlSet, KeepArgs, RoleResult, SetControlArgs},
        projects::ProjectOrigin,
        tasks::{TaskActor, TaskHolder, TaskMailKind, TaskMailbox},
        terminals::DocumentLanguageDelivery,
    },
};

use super::managed_plan::{
    Launching, check_pause,
    history::{self, Asked},
    is_person, paused, refuse_paused,
    route::{self, Choice, PayerAsked},
};
use super::*;
use crate::pty::standing::by_core;

pub(super) struct RoleLaunch {
    pub(super) role: AdapterRole,
    pub(super) row: TerminalRecord,
    pub(super) plan: LaunchPlan,
    trust_project: Option<CanonicalPath>,
    pub(super) account: Option<AccountBinding>,
    owned_key: Option<crate::pty::account_key::Route>,
    pub(super) task: Option<String>,
    pub(super) task_cause: crate::wire::tasks::TaskEventDataCause,
    pub(super) task_start: Option<TaskStart>,
    /// The continuation's payer was proved for this unattended launch.
    pub(super) admitted_prompt: bool,
    refusal_id: Option<String>,
    pub(super) approval: Option<LaunchApproval>,
    pub(super) person_stop_release: Option<String>,
    pub(super) sandbox: SandboxMode,
    pub(super) sandbox_override: Option<SandboxMode>,
    /// The request's own profile, saved with the spawn. A move saves it in its `done`
    /// transaction and a handover from its record.
    save_profile: Option<RoleProfileInput>,
    /// What a role that this launch creates is saved with, before the request's own values.
    new_profile: Option<RoleProfile>,
    /// An explicit account becomes the role's saved account (accounts.md 3.4).
    /// A move writes it in its own `done` transaction instead (5.4).
    pub(super) saves_account: bool,
    /// What the launch does to the account the person chose (accounts.md 3.4).
    pub(super) choice: Choice,
    /// What it does to the client the person chose. `Person`: they chose the one it starts on.
    pub(super) client_choice: Choice,
    /// The person asked for it without a receipt here, so a paused project lets it through.
    pub(super) by_person: bool,
    /// A relaunch has stopped the running agent for it. The pause was checked right before that
    /// stop, and one saved since then does not leave the agent stopped.
    replaces_running: bool,
    /// The start checks the ceiling and the share again before the spawn.
    pub(super) gated: bool,
    /// Who asked for it (`LaunchOptions::gates`).
    gates: Gates,
    person_named_account: bool,
    threshold_continue: Option<(AccountGateStop, bool)>,
    /// The evidence of zero credits before this agent's own question.
    codex_stop: Option<Arc<crate::accounts::restore_proof::CodexStopProof>>,
    /// A move's rollback resumes the binding the move began with, which the
    /// role's current one may no longer be.
    pub(super) rollback: bool,
    /// Automatic work keeps the start bound at every check of this launch.
    start_bound: StartBound,
    /// A move's target must be a subscription without overage at the moment
    /// the spawn is committed: an owner's edit during the launch planning
    /// refuses it (accounts.md 5.3).
    pub(super) non_metered: bool,
    mail_payer: Option<read_mail::PayerProof>,
    confirmed_payer: Option<route::ConfirmedPayer>,
    mail_resume: Option<late_mail::Source>,
    /// This pin proves the payer for an account named by an agent. The approval
    /// still checks the person's current answer about extra charges.
    named_antigravity_pin: bool,
    /// Nobody named the account of this start, no plan takes it, and no session goes on there.
    unnamed: bool,
    pub(super) handover: Option<crate::store::HandoverRecord>,
    /// Keep the saved model and effort until the moved session is verified.
    pub(super) move_preferences: Option<(Option<String>, Option<String>)>,
    /// An unattended recovery attempt, admitted with the spawn (recovery.md, step 4).
    pub(super) recovery: Option<recovery::Admission>,
    /// The queue resumes a conversation on another account of the plan, where adehq copied it
    /// with nobody's press. Nobody is asked for such a start: terms that hold a reason to ask
    /// refuse it. The client may ask whose the conversation is there.
    pub(super) plan_copy: bool,
    pub(super) account_pick: Option<Arc<super::managed_plan::Pick>>,
    /// This role takes the source plain tab after its process tree exits.
    adopting: bool,
    past: Option<past::Selection>,
    /// The row of adehq's line that a restart after a limit carries, written with the spawn.
    sent: Option<HistoryRow>,
    /// How to work, for a role whose client cannot take it with this launch.
    told: Option<NewMail>,
    added_rules: Option<String>,
    held_dispatch_for_reset: bool,
}

#[derive(Default)]
struct StartAttempt {
    pressed: super::managed_plan::PressedCharges,
    antigravity: std::collections::BTreeMap<String, Arc<AntigravityPreflight>>,
    excluded: std::collections::BTreeSet<String>,
    first_refusal: Option<super::Failure>,
    codex_history: Option<CodexHistory>,
    press: Option<order::PersonsPress>,
    held: Option<codex_task_start::Retry>,
    /// A creation's start: the id of the role it saved.
    saved_role: Option<String>,
}

pub(in crate::pty::lifecycle) struct CodexHistory {
    home: CodexHistoryHome,
    session: String,
    cwd: PathBuf,
    check_rollout: bool,
}

enum CodexHistoryHome {
    Account(String),
    Plain(PathBuf),
}

impl CodexHistory {
    pub(in crate::pty::lifecycle) fn on_account(
        account: String,
        session: String,
        cwd: PathBuf,
        check_rollout: bool,
    ) -> Self {
        Self {
            home: CodexHistoryHome::Account(account),
            session,
            cwd,
            check_rollout,
        }
    }

    fn for_resume(
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
        binding: &AdapterSession,
        account: Option<String>,
        cwd: &Path,
    ) -> Result<Option<Self>> {
        if binding.client != AccountClient::Codex {
            return Ok(None);
        }
        let Some(session) = binding.id.clone() else {
            return Ok(None);
        };
        let home = match account {
            Some(id) => CodexHistoryHome::Account(id),
            None => {
                CodexHistoryHome::Plain(plain_resume_home(service, store, row, binding.client)?)
            }
        };
        Ok(Some(Self {
            home,
            session,
            cwd: cwd.to_owned(),
            check_rollout: false,
        }))
    }

    pub(in crate::pty::lifecycle) fn read_payer(
        service: &Service,
        history: Result<Option<(AccountRecord, Self)>>,
    ) -> Option<PaidElsewhere> {
        match history {
            Ok(Some((account, history))) => history.payer(service, &account),
            Ok(None) => None,
            Err(_) => Some(PaidElsewhere::unnamed()),
        }
    }

    fn payer(&self, service: &Service, account: &AccountRecord) -> Option<PaidElsewhere> {
        let same_home = match &self.home {
            CodexHistoryHome::Account(id) => id == &account.account.id,
            CodexHistoryHome::Plain(home) => {
                if !crate::accounts::plain_home(&account.account) {
                    return None;
                }
                let Ok(home) = service.platform.paths.canonicalize(home) else {
                    return Some(PaidElsewhere::unnamed());
                };
                home == account.canonical
            }
        };
        if !same_home {
            return None;
        }
        if !self.cwd.is_dir() {
            return Some(PaidElsewhere::unnamed());
        }
        if self.check_rollout {
            let Some(home) = service.account_home(account) else {
                return Some(PaidElsewhere::unnamed());
            };
            match crate::dialogue::codex::find_session_meta(
                &home.join("sessions"),
                &self.session,
                None,
            ) {
                Ok(Some(_)) => {}
                Ok(None) => return None,
                Err(_) => return Some(PaidElsewhere::unnamed()),
            }
        }
        let Ok(env) = super::moves::billing_environment(service, AccountClient::Codex) else {
            return Some(PaidElsewhere::unnamed());
        };
        service.codex_conversation_payer(account, &self.session, &self.cwd, &env)
    }
}

type PayerRead = Result<(AccountRecord, Option<PaidElsewhere>)>;

struct PausePayer<'a> {
    history: &'a CodexHistory,
    account: String,
    admitted: Option<PaidElsewhere>,
    stops: u64,
}

impl PausePayer<'_> {
    fn account(&self, store: &Store) -> Result<AccountRecord> {
        store
            .account(&self.account)
            .map_err(crate::store::dispatch_journal::at!())?
            .ok_or_else(|| not_found("account", &self.account))
    }

    fn read(&self, service: &Service, store: &SharedStore) -> PayerRead {
        let account = self.account(&store.lock().expect("store poisoned"))?;
        let payer = self.history.payer(service, &account);
        Ok((account, payer))
    }

    fn check(
        &self,
        store: &Store,
        read: &AccountRecord,
        latest: Option<PaidElsewhere>,
    ) -> Result<()> {
        let account = self.account(store)?;
        let same_account = account.file_id == read.file_id
            && account.canonical == read.canonical
            && account.account.client == read.account.client
            && account.account.kind == read.account.kind
            && account.account.sign_in == read.account.sign_in;
        if same_account && (latest.is_none() || latest == self.admitted) {
            return Ok(());
        }
        Err(error(
            ErrorCode::Conflict,
            "The Codex conversation's payer changed while waiting for a pause. Nothing was stopped or started. Review the payer and confirm the replacement again.",
            true,
            json!({"state": "terms_changed"}),
        ))
    }

    fn check_stop(&self, session: &Session) -> Result<()> {
        if session.stops() == self.stops {
            return Ok(());
        }
        Err(error(
            ErrorCode::Interrupted,
            "The agent was stopped before it started",
            false,
            json!({"phase": "checking"}),
        ))
    }
}

impl StartAttempt {
    fn finish_history_offer(
        self,
        service: &Service,
        store: &SharedStore,
        cause: Failure,
    ) -> Failure {
        finish_limit_offer(service, store, cause, self.codex_history)
    }

    fn pin(
        &mut self,
        service: &Service,
        pick: &super::managed_plan::Pick,
        account: &crate::store::AccountRecord,
        launch: &mut LaunchPlan,
        can_choose_again: bool,
    ) -> Result<()> {
        pick.pin(service, account, launch).inspect_err(|cause| {
            if can_choose_again
                && account.account.client == AccountClient::Antigravity
                && cause.code == ErrorCode::AccountUnusable
            {
                self.excluded.insert(account.account.id.clone());
                self.first_refusal.get_or_insert_with(|| cause.clone());
            }
        })
    }
}

fn selected_antigravity(
    store: &Store,
    selection: &ResolveArgs,
) -> Result<Option<crate::store::AccountRecord>> {
    if selection.client != AccountClient::Antigravity {
        return Ok(None);
    }
    let (account, _) = match crate::accounts::select(store, selection) {
        Ok(account) => account,
        Err(cause) if cause.code == ErrorCode::NoAccount => return Ok(None),
        Err(cause) => return Err(cause),
    };
    store.account(&account).map_err(store_failure)
}

#[derive(Clone, Copy)]
pub(super) enum PayerApproval {
    NamedStart,
    SilentDispatch,
    None,
}

pub(super) struct AntigravityPreflight {
    account: crate::store::AccountRecord,
    answer: billing_route::LaunchAnswer,
}

impl AntigravityPreflight {
    pub(super) fn read(
        service: &Service,
        account: Option<crate::store::AccountRecord>,
    ) -> Result<Option<Self>> {
        let Some(mut account) = account.filter(|row| {
            row.account.client == AccountClient::Antigravity && !row.account.has_no_plan()
        }) else {
            return Ok(None);
        };
        let answer = billing_route::read_launch_antigravity(service, &mut account)?;
        Ok(Some(Self { account, answer }))
    }

    pub(super) fn launch_read(&self) -> gate::StartLimitCheck<'_> {
        gate::StartLimitCheck {
            account: Some(&self.account.account.id),
            fresh: self.answer.fresh.as_deref(),
            antigravity_version: Some(self.answer.version.as_ref()),
            ..gate::StartLimitCheck::default()
        }
    }

    pub(super) fn metered_account(&self) -> Option<&str> {
        matches!(self.answer.reading, Err(AntigravityRefusal::ExtraCharges))
            .then_some(self.account.account.id.as_str())
    }

    pub(super) fn payer(
        &self,
        service: &Service,
        launch: &mut RoleLaunch,
        approval: PayerApproval,
    ) -> Result<PayerAsked> {
        let id = &self.account.account.id;
        if launch.account.as_ref().map(|binding| &binding.account_id) != Some(id) {
            return Err(super::managed_plan::changed());
        }
        let proof = self
            .answer
            .reading
            .as_ref()
            .map_err(|cause| *cause)
            .and_then(|reading| {
                billing_route::pin_antigravity_subscription(
                    service,
                    &self.account,
                    &mut launch.plan,
                    Some(reading),
                )
            });
        match proof {
            Ok(()) => {
                launch.named_antigravity_pin = matches!(approval, PayerApproval::NamedStart);
                Ok(PayerAsked::ELSEWHERE)
            }
            Err(AntigravityRefusal::Key) if matches!(approval, PayerApproval::NamedStart) => {
                Ok(PayerAsked::ELSEWHERE)
            }
            Err(
                cause @ (AntigravityRefusal::Limit
                | AntigravityRefusal::Ceiling
                | AntigravityRefusal::SignInChanged),
            ) => Err(cause.error(id)),
            Err(_)
                if matches!(approval, PayerApproval::NamedStart)
                    || (self.answer.unanswered
                        && matches!(approval, PayerApproval::SilentDispatch)) =>
            {
                Ok(PayerAsked::AntigravityUnanswered)
            }
            Err(cause) => Err(cause.error(id)),
        }
    }
}

/// How the account of a start is judged for the last time.
struct AccountCheck {
    gated: bool,
    gates: Gates,
    start_bound: StartBound,
    codex_stop: Option<Arc<crate::accounts::restore_proof::CodexStopProof>>,
    by_person: bool,
    person_named_account: bool,
    threshold_continue: Option<(AccountGateStop, bool)>,
    /// The dispatch that the start answers was queued before its billing terms were known.
    queued: bool,
    rollback: bool,
    non_metered: bool,
}

impl AccountCheck {
    /// The limits, the holds and the payer of the account as they stand now. The time of the full
    /// reading that the person has confirmed, if they did.
    fn judge(
        &self,
        service: &Service,
        store: &Store,
        account: &crate::store::AccountRecord,
        (role_project, project): (&str, Option<&str>),
        recovery: Option<&recovery::Admission>,
        replaces_running: bool,
    ) -> Result<Option<i64>> {
        let owner_named = self.person_named_account && recovery.is_none();
        if !self.gated {
            return Ok(None);
        }
        // A replacement that a pause saved since the stop lets through never costs money. Rules
        // that cannot be read may hold a pause.
        let non_metered = self.non_metered
            || replaces_running
                && !self.by_person
                && paused(service, store, role_project).unwrap_or(true);
        if self.by_person
            && self.queued
            && let Some(refusal) = crate::accounts::moves::metered_refusal(account)
        {
            return Err(refusal);
        }
        if self.by_person
            && (self.gates.asked() || self.gates == Gates::StrictHandover)
            && !self.rollback
            && recovery.is_none()
        {
            if let Some((stop, unread)) = &self.threshold_continue {
                return gate::check_threshold_continue(
                    service, store, account, project, self.gates, stop, *unread,
                );
            }
            return gate::check_person_start_with_account(
                service,
                store,
                account,
                project,
                self.gates,
                (non_metered, owner_named),
            );
        }
        // A move's rollback returns to work that was already running there.
        if !self.rollback {
            gate::refuse_held(store, &account.account.id)?;
        }
        if non_metered && let Some(refusal) = crate::accounts::moves::metered_refusal(account) {
            return Err(refusal);
        }
        // A limit or a reading can change while a relaunch waits.
        let refusal = match recovery {
            Some(admission) => admission.start_refusal(service, store, account, project)?,
            None => {
                let at = now();
                if self.gates.sees_stops() {
                    gate::asked_refusal_with_proof(
                        service,
                        store,
                        account,
                        project,
                        at,
                        self.gates,
                        (self.codex_stop.as_deref(), owner_named),
                    )
                } else {
                    let fresh_ms = service.accounts.limits.fresh_ms;
                    gate::start_refusal_for(store, account, project, at, fresh_ms, owner_named)
                }
                .map_err(crate::store::dispatch_journal::at!())?
            }
        };
        // A reading that reaches the bound between the look and the spawn leaves the work queued.
        let refusal = refusal
            .or_else(|| gate::start_bound::refusal(service, account, now(), self.start_bound));
        refusal.map_or(Ok(None), Err)
    }
}

impl RoleLaunch {
    fn account_check(&self, asks: Option<&Principal>) -> AccountCheck {
        AccountCheck {
            gated: self.gated,
            gates: self.gates,
            start_bound: self.start_bound,
            codex_stop: self.codex_stop.clone(),
            by_person: self.by_person || asks.is_some_and(is_person),
            person_named_account: self.person_named_account && asks.is_some_and(is_person),
            threshold_continue: self
                .threshold_continue
                .clone()
                .filter(|_| asks.is_some_and(is_person)),
            queued: (self.task_start.as_ref()).is_some_and(TaskStart::by_the_queue),
            rollback: self.rollback,
            non_metered: self.non_metered
                || self.plan.antigravity_pin.is_some() && !self.named_antigravity_pin,
        }
    }

    /// What `launch_role` judges after the stop, while the agent that it replaces still runs.
    fn check_account_before_stop(
        &self,
        service: &Service,
        store: &Store,
        asks: &Principal,
        replaces_running: bool,
    ) -> Result<()> {
        let Some(binding) = &self.account else {
            return Ok(());
        };
        let account = store
            .account(&binding.account_id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", &binding.account_id))?;
        self.account_check(Some(asks))
            .judge(
                service,
                store,
                &account,
                (&self.role.project_id, self.row.project_id.as_deref()),
                self.recovery.as_ref(),
                replaces_running,
            )
            .map(|_| ())
    }

    /// The owner's rules about models for a request, beside `check_pause`. The person may start
    /// past them, and the picker has asked them of the account it chose.
    fn check_model(&self, service: &Service, store: &Store, asks: &Principal) -> Result<()> {
        if is_person(asks) || self.account_pick.is_some() || self.role.local.is_some() {
            return Ok(());
        }
        Launching::read(
            store,
            &self.role,
            &self.row.id,
            self.account
                .as_ref()
                .map(|account| account.account_id.as_str()),
            self.plan.generation.binding.session_mode,
        )?
        .check(service, store)
    }

    fn preflight_replacement(
        &self,
        service: &Service,
        store: &Store,
        mode: SandboxMode,
    ) -> Result<()> {
        sandbox_preflight(service, mode, store, self.row.worktree_id.as_deref())?;
        sandbox_launch_preflight(
            service,
            mode,
            store,
            &self.plan,
            self.account
                .as_ref()
                .map(|account| account.account_id.as_str()),
        )?;
        // A replay has no account and reads none of the person's settings.
        let Some(account) = &self.account else {
            return Ok(());
        };
        check_permission(
            self.role.client,
            self.role.permission(),
            &self.plan.generation.home,
            &self.plan.spec.cwd,
            &self.plan.spec.env,
        )?;
        crate::accounts::gate::refuse_held(store, &account.account_id)
    }

    /// Before reading the approval, validate a person's live payer proof even when the route has
    /// already asked for limits. An agent's start keeps its own one question (accounts.md 4.4).
    pub(super) fn ask_payer(
        &self,
        service: &Service,
        store: &SharedStore,
        asks: &Principal,
        asked: bool,
    ) -> Result<PayerAsked> {
        if let Some(payer) = &self.confirmed_payer {
            let account = self.account.as_ref().ok_or_else(internal)?;
            payer.recheck(
                service,
                &store.lock().expect("store poisoned"),
                &account.account_id,
                self.gates,
            )?;
        }
        let account = self.account.as_ref().filter(|_| !asked);
        let Some(account) = account.map(|account| account.account_id.as_str()) else {
            return Ok(PayerAsked::ELSEWHERE);
        };
        let on = (self.role.project_id.as_str(), account);
        route::ask_payer(service, store, asks, on, self.row.cwd_canonical.as_path())
    }

    fn refuse_metered(&self, store: &Store) -> Result<()> {
        let Some(binding) = &self.account else {
            return Ok(());
        };
        let account = store.account(&binding.account_id).map_err(store_failure)?;
        let refusal = (account.as_ref()).and_then(crate::accounts::moves::metered_refusal);
        refusal.map_or(Ok(()), Err)
    }

    pub(super) fn approval_check(
        &self,
        receipt: &Receipt,
        approval_id: Option<&str>,
        account_id: Option<String>,
        registered_role: bool,
        prompt: Option<String>,
        payer: PayerAsked,
    ) -> LaunchApproval {
        LaunchApproval {
            request: ApprovalRequest::for_receipt(&receipt.request, approval_id),
            principal: receipt.request.principal.clone(),
            op: receipt.request.op.clone(),
            sandbox_override: self.sandbox_override,
            selection: self.account.as_ref().map(|_| ResolveArgs {
                client: self.role.client,
                account_id,
                role_id: registered_role.then(|| self.role.id.clone()),
                project_id: Some(self.role.project_id.clone()),
            }),
            session: (self.plan.generation.previous.as_ref())
                .and_then(|session| session.id.clone()),
            payer,
            unnamed: self.unnamed,
            new_role: !registered_role,
            managed: super::super::managed::writes_in_dialogue(&self.plan.generation),
            prompt,
            same_maker: self.task_start.as_ref().and_then(|start| {
                let asked = start.args.same_maker.as_ref()?;
                Some((start.args.task_id.clone(), asked.why.clone()))
            }),
            checked: None,
        }
    }

    fn approve_replacement(
        &self,
        service: &Arc<Service>,
        store: &Store,
        approval: &LaunchApproval,
    ) -> Result<(Checked, SandboxMode)> {
        let terms = approval.terms(service, store, &self.role, &self.row)?;
        if self.plan_copy {
            LaunchApproval::refuse_asking(&terms)?;
        }
        let checked = service
            .approvals
            .check(service, store, &approval.request, terms.clone())?;
        LaunchApproval::require_planned_account(&terms, self.account.as_ref())?;
        let mode = terms.subject.terms.sandbox.unwrap_or_default();
        self.preflight_replacement(service, store, mode)?;
        Ok((checked, mode))
    }

    /// Ask the launch checks while an idle-dispatch source is still alive.
    pub(super) fn check_idle_dispatch(
        &self,
        service: &Arc<Service>,
        store: &Store,
        principal: &Principal,
    ) -> Result<()> {
        let approval = self.approval.as_ref().ok_or_else(internal)?;
        self.check_model(service, store, principal)?;
        if let Some(binding) = &self.account {
            let account = store
                .account(&binding.account_id)
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(|| not_found("account", &binding.account_id))?;
            service.require_start_key(&account)?;
            service.require_account_home(&account)?;
            gate::refuse_held(store, &binding.account_id)?;
            if is_person(principal)
                && self
                    .task_start
                    .as_ref()
                    .is_some_and(|start| start.queued.is_some())
                && let Some(refusal) = crate::accounts::moves::metered_refusal(&account)
            {
                return Err(refusal);
            }
            if let Some(refusal) = gate::asked_refusal_with_proof(
                service,
                store,
                &account,
                self.row.project_id.as_deref(),
                now(),
                Gates::of(principal).without_full_confirmation(),
                (self.codex_stop.as_deref(), false),
            )
            .map_err(crate::store::dispatch_journal::at!())?
            {
                return Err(refusal);
            }
            if let Some(refusal) =
                gate::start_bound::refusal(service, &account, now(), self.start_bound)
            {
                return Err(refusal);
            }
        }
        self.approve_replacement(service, store, approval)?;
        Ok(())
    }
}

pub(super) struct TaskStart {
    pub(super) caller: crate::ipc::Caller,
    pub(super) args: crate::wire::tasks::TaskAssignArgs,
    pub(super) subject: Option<crate::wire::tasks::TaskSubject>,
    pub(super) prompt: String,
    pub(super) review_pool: Option<crate::tasks::independence::Pool>,
    pub(super) review_manifest: Option<crate::git::ReviewManifest>,
    /// As the brief was written, so that writing it again gives the same text.
    pub(super) checks: bool,
    pub(super) queued: Option<(String, String)>,
    /// A press of the agent takes the queued letter along. That press speaks for the account.
    pub(super) carried: bool,
}

impl TaskStart {
    /// The queue starts the agent for this task, and nobody has pressed.
    fn by_the_queue(&self) -> bool {
        self.queued.is_some() && !self.carried
    }
}

pub(super) struct LaunchOptions<'a> {
    pub(super) managed: Option<bool>,
    pub(super) account_id: Option<&'a str>,
    pub(super) registered_role: bool,
    pub(super) prompt: Option<&'a str>,
    pub(super) mail: LaunchMail,
    pub(super) resume: Option<&'a AdapterSession>,
    /// A start passes the gates of accounts.md 4.4. The rollback of a move
    /// returns to the account it left, so it does not.
    pub(super) gated: bool,
    /// The admission of a recovery has judged those gates on the account's record as it stands
    /// after an announced reset, which the stored reading cannot show: planning does not ask them.
    pub(super) gates_judged: bool,
    /// Whether the start is held at the start bound: only the queue's resume of an entry that no
    /// person gave. It goes with the launch to the last check before the spawn.
    pub(super) start_bound: StartBound,
    /// The quota read already made or the time left to ask on this press.
    pub(super) limit_check: Option<gate::StartLimitCheck<'a>>,
    /// How this start passes the gates when it does (`gated`, `gates_judged`): `Strict` for what
    /// adehq starts by itself.
    pub(super) gates: Gates,
    /// What Codex said a resume of this role goes on with, read before the source of a move was
    /// stopped. Without it the plan step asks.
    pub(super) codex_rights: Option<&'a ResumeRights>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LaunchMail {
    None,
    /// Add mail instructions only when the route already sends a launch prompt.
    WithPrompt,
    /// Queued mail can be the first prompt on this launch.
    FirstPrompt,
    /// A person's agent.start with no task. Only this prompt can set role rules.
    OwnerAssignment,
}

pub(super) fn read_dispatch_mail(store: &Store, role: &str) -> Result<Option<String>> {
    if !store.has_unread_dispatch(role).map_err(store_failure)? {
        return Ok(None);
    }
    let count = store.role_queued_mail(role).map_err(store_failure)?.len() as u64;
    Ok(Some(crate::agents::open_wait::read_mail(count)))
}

fn refuse_handover_arguments(args: &RelaunchArgs) -> Result<()> {
    if args.handover.is_none() {
        return Ok(());
    }
    if args.managed.is_some() {
        return Err(invalid("/args/managed"));
    }
    let refuse = |reason: &str| {
        error(
            ErrorCode::InvalidArgument,
            "A handover needs a new session and no prompt of its own",
            false,
            json!({"pointer": "/args/handover", "reason": reason}),
        )
    };
    if args.session == AdapterSessionMode::Resume {
        return Err(refuse("handover_with_resume"));
    }
    if args.prompt.is_some() {
        return Err(refuse("prompt_with_handover"));
    }
    Ok(())
}

/// "Restart and go on" brings the same session back as it was, with adehq's own line as its
/// message (recovery.md, a role that stands at its limit).
fn refuse_go_on_arguments(args: &RelaunchArgs) -> Result<()> {
    if args.go_on.is_none() {
        return Ok(());
    }
    let others = [
        ("/args/session", args.session != AdapterSessionMode::Resume),
        ("/args/client", args.client.is_some()),
        ("/args/account_id", args.account_id.is_some()),
        ("/args/by_plan", args.by_plan),
        ("/args/model", args.model.is_some()),
        ("/args/effort", args.effort.is_some()),
        ("/args/prompt", args.prompt.is_some()),
        ("/args/managed", args.managed.is_some()),
        ("/args/sandbox", args.sandbox.is_some()),
        ("/args/profile", args.profile.is_some()),
        ("/args/handover", args.handover.is_some()),
        ("/args/recovery_revision", args.recovery_revision.is_some()),
    ];
    match others.iter().find(|(_, given)| *given) {
        Some((pointer, _)) => Err(invalid(pointer)),
        None => Ok(()),
    }
}

fn direct_launch_gates(
    receipt: &Receipt,
    confirmation: Option<&ConfirmFullLimit>,
    named: bool,
    by_plan_or_move: bool,
) -> Result<Gates> {
    let principal = &receipt.request.principal;
    let Some(confirmation) = confirmation else {
        return Ok(Gates::of(principal));
    };
    if !is_person(principal) {
        return Err(error(
            ErrorCode::PermissionDenied,
            "Only the owner can confirm a start at the last known limit",
            false,
            json!({"reason": "owner_only", "pointer": "/args/confirm_full_limit"}),
        ));
    }
    if !named || by_plan_or_move {
        return Err(invalid("/args/confirm_full_limit"));
    }
    let read_at = parse_limit_timestamp(&confirmation.read_at)
        .ok_or_else(|| invalid("/args/confirm_full_limit/read_at"))?;
    Ok(Gates::PressedAtFull(gate::FullLimitPress {
        read_at,
        confirm_extra_charge: confirmation.confirm_extra_charge,
    }))
}

/// A stale confirmation cannot start a newer generation. Name its account when the same
/// role has already resumed on another account.
fn relaunch_generation(
    store: &Store,
    role: &AdapterRole,
    row: &TerminalRecord,
    args: &RelaunchArgs,
) -> Result<()> {
    let Err(cause) = expect_generation(row.generation, Some(args.expect_generation)) else {
        return Ok(());
    };
    if row.generation > args.expect_generation
        && args.session == AdapterSessionMode::Resume
        && args.confirm_unknown_limit.is_some()
        && let Some(expected) = args.expect_account_id.as_deref()
        && let Ok(binding) = verified_binding(role)
        && let Ok(Some(previous)) = store.claude_account(&row.id, args.expect_generation)
        && previous.client == binding.client
        && previous.account_id == expected
        && let Ok(Some(actual)) = resume_source(store, row, binding)
        && let Err(mut changed) = route::shown(Some(expected), Some(&actual))
    {
        changed
            .details
            .insert("current".into(), json!(row.generation));
        return Err(changed);
    }
    Err(cause)
}

fn with_start_message(mut brief: String, prompt: Option<&str>) -> String {
    if let Some(message) = prompt {
        brief.push('\n');
        brief.push_str(message);
    }
    brief
}

pub(super) fn person_stop_refusal(role: &AdapterRole) -> super::Failure {
    error(
        ErrorCode::Conflict,
        "A person stopped this agent",
        false,
        json!({"reason": "stopped_by_person", "role_id": role.id}),
    )
}

/// What a relaunch is refused for on any account, with the role, its terminal and the session a
/// resume goes on with.
fn relaunchable(
    service: &Service,
    store: &Store,
    receipt: &Receipt,
    args: &RelaunchArgs,
    approval_id: Option<&str>,
) -> Result<(
    AdapterRole,
    TerminalRecord,
    Option<AdapterSession>,
    Option<u64>,
)> {
    let principal = &receipt.request.principal;
    let resumes = args.session == AdapterSessionMode::Resume;
    crate::ipc::control::grants::check_role_mutation(
        store,
        principal,
        "agent.relaunch",
        &args.role_id,
    )?;
    crate::supervisor::duty::check_relaunch(
        store,
        principal,
        &args.role_id,
        args.recovery_revision,
        resumes,
    )?;
    let role = live_role(store, &args.role_id)?;
    check_pause(service, store, principal, &role.project_id)?;
    super::handovers::refuse(store, &role.id)?;
    let row = role_terminal(store, &role)?;
    relaunch_generation(store, &role, &row, args)?;
    let preference = crate::ipc::control::grants::sandbox_preference(
        store,
        principal,
        "agent.relaunch",
        &role,
        args.sandbox,
    )?;
    if approval_id.is_none() {
        sandbox_preflight(service, preference.mode, store, row.worktree_id.as_deref())?;
    }
    if !resumes {
        return Ok((role, row, None, None));
    }
    let (binding, pristine) = match verified_binding(&role) {
        Ok(binding) => (binding.clone(), None),
        Err(refusal)
            if (!by_core(principal) || args.go_on.is_some())
                && args.prompt.is_none()
                && args.account_id.is_none()
                && !args.by_plan
                && args.wait_ms.unwrap_or(0) == 0 =>
        {
            let Some(idle) = service.pty.pristine_resume(service, store, &row, &role)? else {
                return Err(refusal);
            };
            (idle.binding, Some(idle.position))
        }
        Err(refusal) => return Err(refusal),
    };
    if args.client.is_some_and(|client| client != binding.client) {
        return Err(invalid("/args/client"));
    }
    check_lease(store, &role, &row, &binding, true)?;
    Ok((role, row, Some(binding), pristine))
}

fn client_required(message: &str) -> Failure {
    error(
        ErrorCode::InvalidArgument,
        message,
        false,
        json!({"at": "/args/client", "reason": "client_required"}),
    )
}

/// A client without the `role_profile` capability takes no profile, so a request that sets one for
/// it is refused. A clear is not (control.md 4.1). Every client of today has it.
pub(super) fn refuse_profile_client(
    profile: Option<RoleProfileInput>,
    client: AccountClient,
) -> Result<()> {
    if !client.definition().capabilities.role_profile
        && profile.is_some_and(RoleProfileInput::sets_a_value)
    {
        return Err(error(
            ErrorCode::Unsupported,
            "The answer language and full access are not available for this client",
            false,
            json!({"what": "role_profile_client", "client": client}),
        ));
    }
    Ok(())
}

/// Full access against the Claude Code settings of the account a handover starts, before the
/// running agent stops. An account that is gone is for the launch to name.
pub(super) fn permission_preflight(
    service: &Service,
    store: &Store,
    role: &AdapterRole,
    client: AccountClient,
    account: Option<&str>,
    cwd: &Path,
) -> Result<()> {
    if client != AccountClient::ClaudeCode
        || role.permission().is_default()
        || role_project_record(store, &role.project_id)?.origin == ProjectOrigin::Sandbox
    {
        return Ok(());
    }
    let home = match account {
        Some(id) => store
            .account(id)
            .map_err(store_failure)?
            .and_then(|row| service.account_home(&row)),
        None => Some(service.platform.paths.home().join(client.plain_home())),
    };
    let Some(home) = home else {
        return Ok(());
    };
    check_permission(
        client,
        role.permission(),
        &home,
        cwd,
        &terminal_environment(service)?,
    )
}

fn control_invalid(pointer: &str, reason: &str) -> Failure {
    error(
        ErrorCode::InvalidArgument,
        "Invalid role control set",
        false,
        json!({"pointer": pointer, "reason": reason}),
    )
}

fn generated_title(set: ControlSet, started_in_role: bool, roles: &[AdapterRole]) -> String {
    let base = match set {
        ControlSet::Pm => "PM",
        ControlSet::Lead if started_in_role => "Development Lead",
        ControlSet::Lead => "Lead",
        ControlSet::Duty => "Duty",
        ControlSet::Worker => "Worker",
        ControlSet::Reviewer => "Reviewer",
        ControlSet::Agent => "Agent",
    };
    let mut title = base.to_owned();
    let mut number = 2;
    while roles
        .iter()
        .any(|role| same_title(role.shown_title(), &title))
    {
        title = format!("{base} {number}");
        number += 1;
    }
    title
}

fn same_title(one: &str, other: &str) -> bool {
    one.trim().eq_ignore_ascii_case(other.trim())
}

pub(crate) fn worktree_sandbox_availability(
    service: &Service,
) -> crate::wire::session::WorktreeSandboxAvailability {
    let reason = service
        .platform
        .sandbox
        .worktree_unavailable(service.platform.pty.as_ref(), false);
    crate::wire::session::WorktreeSandboxAvailability {
        available: reason.is_none(),
        reason: reason.map(str::to_owned),
    }
}

pub(super) fn sandbox_preflight(
    service: &Service,
    mode: SandboxMode,
    store: &Store,
    worktree: Option<&str>,
) -> Result<()> {
    if mode == SandboxMode::Off {
        return Ok(());
    }
    if let Some(reason) = service
        .platform
        .sandbox
        .worktree_unavailable(service.platform.pty.as_ref(), true)
    {
        return Err(match reason {
            "sandbox_macos_unavailable" | "sandbox_windows_unavailable" => error(
                ErrorCode::Unsupported,
                "Worktree sandbox is unavailable on this platform",
                false,
                json!({"what": "sandbox_platform_unavailable"}),
            ),
            "sandbox_setup_failed" => error(
                ErrorCode::SpawnFailed,
                "Bubblewrap could not open a PTY in a private namespace. Check user namespaces and mount permissions",
                false,
                json!({"platform_code": reason}),
            ),
            _ => error(
                ErrorCode::SpawnFailed,
                "Install Bubblewrap to use the worktree sandbox",
                false,
                json!({"platform_code": reason}),
            ),
        });
    }
    let tree = worktree
        .map(|id| store.worktree(id))
        .transpose()
        .map_err(store_failure)?
        .flatten()
        .filter(|tree| {
            tree.location != worktrees::Location::Main && tree.state == worktrees::State::Ready
        })
        .ok_or_else(|| {
            error(
                ErrorCode::SpawnFailed,
                "Worktree sandbox needs a linked worktree",
                false,
                json!({"platform_code": "sandbox_linked_worktree_required"}),
            )
        })?;
    if real_sandbox(service, mode) {
        let project = store
            .project(&tree.project_id)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        sandbox_checkout(service, &project, &tree)?
            .validate(&service.git)
            .map_err(|_| {
                error(
                    ErrorCode::SpawnFailed,
                    "Check the registered branch and linked worktree paths",
                    false,
                    json!({"platform_code":"sandbox_linked_worktree_required"}),
                )
            })?;
    }
    Ok(())
}

pub(super) fn sandbox_account_preflight(
    service: &Service,
    mode: SandboxMode,
    store: &Store,
    client: AccountClient,
    account: Option<&str>,
) -> Result<()> {
    if !real_sandbox(service, mode) {
        return Ok(());
    }
    if client == AccountClient::OpenCode2 {
        return Err(sandbox_error("OpenCode 2 requires its private server"));
    }
    let platform = &service.platform;
    let paths = platform.paths.as_ref();
    let home = if let Some(id) = account {
        let record = store
            .account(id)
            .map_err(store_failure)?
            .ok_or_else(|| sandbox_error("The selected account is missing"))?;
        if record.account.client != client
            || !paths
                .file_id(record.canonical.as_path())
                .is_ok_and(|id| id.same_object(&record.file_id))
            || paths
                .canonicalize(Path::new(&record.account.home.path))
                .ok()
                .as_ref()
                != Some(&record.canonical)
        {
            return Err(sandbox_error("The selected client home changed"));
        }
        record.canonical.as_path().to_owned()
    } else {
        default_sandbox_home(paths, client)?
    };
    if worktree_sandbox::needs_proxy(client, &home, || platform.secrets.status())
        .map_err(sandbox_io)?
    {
        drop(worktree_sandbox::start_proxy(platform).map_err(sandbox_io)?);
    }
    Ok(())
}

fn sandbox_launch_preflight(
    service: &Service,
    mode: SandboxMode,
    store: &Store,
    plan: &LaunchPlan,
    account: Option<&str>,
) -> Result<()> {
    let client = plan.generation.binding.client;
    sandbox_account_preflight(service, mode, store, client, account)?;
    sandbox_storage_preflight(service, mode, store, plan, account)
}

pub(super) fn sandbox_storage_preflight(
    service: &Service,
    mode: SandboxMode,
    store: &Store,
    plan: &LaunchPlan,
    account: Option<&str>,
) -> Result<()> {
    let client = plan.generation.binding.client;
    if client != AccountClient::Codex || !real_sandbox(service, mode) {
        return Ok(());
    }
    let home = match account {
        Some(id) => {
            let record = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(|| sandbox_error("The selected account is missing"))?;
            if !crate::accounts::plain_home(&record.account) {
                return Ok(());
            }
            record.canonical.as_path().to_owned()
        }
        None => default_sandbox_home(service.platform.paths.as_ref(), client)?,
    };
    super::codex_storage::linked_grants(&service.platform, &home, &plan.spec)?;
    Ok(())
}

/// The kind of work a start will be, before its role is made: only the choice of clients that can
/// do it depends on that here.
fn start_kind(
    store: &Store,
    caller: &crate::ipc::Caller,
    args: &StartArgs,
    principal: &crate::wire::common::Principal,
    had: Option<crate::pick::Kind>,
) -> Result<crate::pick::Kind> {
    use crate::pick::Kind;
    use crate::wire::{control::ControlStartedBy, tasks::TaskDispatchPurpose};
    let owner = crate::ipc::control::grants::started_by(principal) == ControlStartedBy::Owner;
    let set = match &args.control {
        Some(control) => control.set,
        None if owner => ControlSet::for_owner_key(&args.role.key),
        None => ControlSet::Worker,
    };
    let kind = had.unwrap_or(match set {
        ControlSet::Pm | ControlSet::Lead | ControlSet::Duty => Kind::Standing,
        _ => Kind::Implementation,
    });
    let Some(task) = &args.task else {
        return Ok(kind);
    };
    if task.purpose == TaskDispatchPurpose::Review {
        return Ok(Kind::Review);
    }
    if kind == Kind::Standing {
        return Ok(kind);
    }
    let task = crate::tasks::chain::find(store, caller, "agent.start", &task.task_id)?;
    Ok(super::managed_plan::task_kind(task.summary.kind))
}

/// What a start reads with the project's order.
struct StartFacts {
    role: AdapterRole,
    row: TerminalRecord,
    location: Location,
    registered_role: bool,
    project: ProjectRecord,
    stored_prompt: Option<String>,
    adoption: Option<adoption::Source>,
    basis: Basis,
}

enum StartRead {
    /// The same request has been carried out already.
    Done(JsonObject),
    Goes(Box<StartFacts>),
}

impl Manager {
    pub(crate) fn set_role_sandbox(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &Principal,
        args: &SetSandboxArgs,
    ) -> Result<RoleResult> {
        let project = role_project(store, &args.role_id)?;
        let operations = self.project_role_operations(&project);
        let _order = operations.lock().expect("role operations poisoned");
        let mut store = store.lock().expect("store poisoned");
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut role = live_role(&store, &args.role_id)?;
        let preference = crate::ipc::control::grants::sandbox_preference(
            &store,
            principal,
            "role.set_sandbox",
            &role,
            Some(args.sandbox),
        )?;
        if preference != role.sandbox_preference() {
            let at = now();
            store
                .apply(&[Change::SetRoleSandbox(&role.id, &preference, at)])
                .map_err(store_failure)?;
            role.sandbox = Some(preference.mode);
            role.sandbox_by = preference.by;
            role.updated_at = timestamp(at);
            self.live_role_view(&store, &mut role);
            service.hub.publish(
                SubscriptionData::RoleUpdated { role: role.clone() },
                Some(project),
            );
        } else {
            self.live_role_view(&store, &mut role);
        }
        Ok(RoleResult { role })
    }

    /// The owner's saved profile of a role. It works from the role's next launch
    /// (control.md 4.1); `grants` has refused every other caller. The client goes back to the
    /// plan at once: an agent that waits for an account looks at the whole plan.
    pub(crate) fn set_role_profile(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        principal: &Principal,
        args: &SetProfileArgs,
    ) -> Result<RoleResult> {
        let project = role_project(store, &args.role_id)?;
        let operations = self.project_role_operations(&project);
        let _order = operations.lock().expect("role operations poisoned");
        let shared = store;
        let mut store = shared.lock().expect("store poisoned");
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut role = live_role(&store, &args.role_id)?;
        refuse_profile_client(Some(args.patch()), role.client)?;
        let saved = role.profile;
        let profile = role.patch_profile(Some(args.patch())).unwrap_or_default();
        let client = args
            .client_chosen
            .map(|chosen| -> Result<_> {
                let row = role_terminal(&store, &role)?;
                let saved = store.chosen_client(&row.id).map_err(store_failure)?;
                let client = chosen.then(|| saved.unwrap_or(role.client));
                Ok((client != saved).then_some((row, client)))
            })
            .transpose()?
            .flatten();
        if role.profile == saved && client.is_none() {
            self.live_role_view(&store, &mut role);
            return Ok(RoleResult { role });
        }
        let at = now();
        let back_to_plan = client.as_ref().filter(|(_, client)| client.is_none());
        {
            let episode = back_to_plan
                .map(|_| crate::supervisor::duty::look_again(&store, &role.id, at))
                .transpose()
                .map_err(store_failure)?
                .flatten();
            let mut changes = Vec::new();
            if role.profile != saved {
                changes.push(Change::SetRoleProfile(&role.id, profile, at));
            }
            if let Some((row, client)) = &client {
                changes.push(Change::SetChosenClient(&row.id, *client));
            }
            if let Some(episode) = &episode {
                changes.push(Change::PutRecovery(crate::store::RecoveryWrite {
                    policy: None,
                    episode: Some(episode),
                    history: &[],
                    mail: None,
                }));
            }
            store.apply(&changes).map_err(store_failure)?;
        }
        if role.profile != saved {
            role.updated_at = timestamp(at);
        }
        self.live_role_view(&store, &mut role);
        service.hub.publish(
            SubscriptionData::RoleUpdated { role: role.clone() },
            Some(project),
        );
        drop(store);
        if let Some((row, _)) = back_to_plan {
            self.move_once_more(service, shared, row, Default::default());
        }
        Ok(RoleResult { role })
    }

    /// The owner puts the app-wide permission on the roles that exist, from their next launch
    /// (control.md 4.1). One transaction; a role that runs goes on as it was launched.
    pub(crate) fn apply_permission_default(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &Principal,
        args: &ApplyPermissionDefaultArgs,
    ) -> Result<ApplyPermissionDefaultResult> {
        let mut store = store.lock().expect("store poisoned");
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        if args.permission != service.new_roles_permission() {
            return Err(error(
                ErrorCode::Conflict,
                "The setting for new roles has changed",
                false,
                json!({"state": "setting_changed"}),
            ));
        }
        let mut counts = ApplyPermissionDefaultResult::default();
        let mut changed = Vec::new();
        for mut role in store.roles(None, false).map_err(store_failure)? {
            if !role.client.definition().capabilities.role_profile {
                counts.unsupported += 1;
            } else if role.permission() == args.permission {
                counts.unchanged += 1;
            } else {
                let patch = RoleProfileInput {
                    permission: Some(args.permission),
                    ..RoleProfileInput::default()
                };
                let profile = role.patch_profile(Some(patch)).unwrap_or_default();
                changed.push((role, profile));
            }
        }
        counts.changed = changed.len();
        let at = now();
        let changes: Vec<_> = changed
            .iter()
            .map(|(role, profile)| Change::SetRoleProfile(&role.id, *profile, at))
            .collect();
        store.apply(&changes).map_err(store_failure)?;
        for (mut role, _) in changed {
            role.updated_at = timestamp(at);
            self.live_role_view(&store, &mut role);
            let project = role.project_id.clone();
            service
                .hub
                .publish(SubscriptionData::RoleUpdated { role }, Some(project));
        }
        Ok(counts)
    }

    pub(crate) fn set_role_control(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &Principal,
        args: &SetControlArgs,
    ) -> Result<RoleResult> {
        let compaction_changed = args.idle_compaction.is_some()
            || args.restart_path.is_some()
            || args.corrections_path.is_some();
        if compaction_changed && principal.kind != crate::wire::common::PrincipalKind::Owner {
            return Err(crate::ipc::control::grants::denied(
                principal.set,
                "role.set_control",
                "owner_only",
            ));
        }
        let apply_compaction = |control: &mut ControlRole| {
            if let Some(enabled) = args.idle_compaction {
                control.idle_compaction = enabled;
            }
            if let Some(path) = &args.restart_path {
                control.restart_path = Some(path.clone());
            }
            if let Some(path) = &args.corrections_path {
                control.corrections_path = Some(path.clone());
            }
        };
        let policy = |control: &ControlRole| {
            (
                control.set,
                control.idle_compaction,
                control.restart_path.clone(),
                control.corrections_path.clone(),
            )
        };
        let prepared = if compaction_changed {
            let (role, project, settings) = {
                let store = store.lock().expect("store poisoned");
                let role = live_role(&store, &args.role_id)?;
                let project = role_project_record(&store, &role.project_id)?;
                let settings = store
                    .compaction_settings(&role.project_id)
                    .map_err(store_failure)?;
                (role, project, settings)
            };
            let original = role.control.as_ref().ok_or_else(internal)?;
            let mut prospective = original.clone();
            if let Some(set) = args.set {
                prospective.set = set;
            }
            apply_compaction(&mut prospective);
            let validated = if prospective.idle_compaction
                || args.restart_path.is_some()
                || args.corrections_path.is_some()
            {
                crate::claude::compaction::validate_update(
                    service.platform.paths.as_ref(),
                    &project.canonical_path,
                    &settings,
                    &settings,
                    [(original, &prospective)],
                )
            } else {
                Ok(())
            };
            Some((policy(original), project, settings, validated))
        } else {
            None
        };
        let result = self.update_role_control(
            service,
            store,
            principal,
            &args.role_id,
            &[],
            |store, role, control| {
                if let Some((before, project, settings, _)) = &prepared {
                    let fresh = role_project_record(store, &role.project_id)?;
                    if policy(control) != *before
                        || fresh.canonical_path != project.canonical_path
                        || fresh.file_id != project.file_id
                        || store
                            .compaction_settings(&role.project_id)
                            .map_err(store_failure)?
                            != *settings
                    {
                        return Err(control_invalid("/args", "memory_selection_changed"));
                    }
                }
                if let Some(set) = args.set {
                    let mode = store
                        .agent_mode(&role.project_id)
                        .map_err(store_failure)?
                        .ok_or_else(|| not_found("project", &role.project_id))?;
                    if (mode == AdapterAgentMode::Single) != (set == ControlSet::Agent) {
                        return Err(control_invalid("/args/set", "set_not_allowed_in_mode"));
                    }
                    control.set = set;
                }
                if args.idle_compaction == Some(true)
                    && !crate::claude::compaction::standing(control, role.standing.is_some())
                {
                    return Err(control_invalid(
                        "/args/idle_compaction",
                        "standing_role_required",
                    ));
                }
                if let Some((_, _, _, validated)) = prepared {
                    validated.map_err(|reason| control_invalid("/args", reason))?;
                    apply_compaction(control);
                }
                Ok(None)
            },
        )?;
        if compaction_changed {
            service.trace("compaction.role_policy.saved");
        }
        Ok(result)
    }

    pub(crate) fn confirm_role_memory(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &Principal,
        args: &crate::wire::projects::MemoryConfirmArgs,
        snapshot: crate::ipc::dispatch::project_memory::Snapshot,
        prepared: ControlRole,
    ) -> Result<RoleResult> {
        let role_id = args.scope.role_id.as_deref().ok_or_else(internal)?;
        let result = self.update_role_control(
            service,
            store,
            principal,
            role_id,
            &args.paths,
            |store, _, control| {
                snapshot.revalidate(store, &args.scope)?;
                control.corrections_path = prepared.corrections_path;
                control.restart_path = prepared.restart_path;
                control.idle_compaction = true;
                Ok(None)
            },
        )?;
        service.trace("compaction.discovery.role_confirmed");
        Ok(result)
    }

    pub(crate) fn keep_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        principal: &Principal,
        args: &KeepArgs,
        approval: &ApprovalRequest,
    ) -> Result<RoleResult> {
        self.update_role_control(
            service,
            store,
            principal,
            &args.role_id,
            &[],
            |store, role, control| {
                crate::ipc::control::grants::check_role_mutation(
                    store,
                    principal,
                    "role.keep",
                    &role.id,
                )?;
                control.keep = args.keep.then(|| ControlKeep {
                    until: args.until.clone(),
                });
                service
                    .approvals
                    .check(service, store, approval, approval.role_terms(role))
                    .map(Some)
            },
        )
    }

    fn update_role_control(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &Principal,
        role_id: &str,
        confirmed_memory: &[String],
        update: impl FnOnce(&Store, &AdapterRole, &mut ControlRole) -> Result<Option<Checked>>,
    ) -> Result<RoleResult> {
        let project = role_project(store, role_id)?;
        let operations = self.project_role_operations(&project);
        let _order = operations.lock().expect("role operations poisoned");
        let store = store.lock().expect("store poisoned");
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut role = live_role(&store, role_id)?;
        let mut control = role.control.clone().ok_or_else(internal)?;
        let checked = update(&store, &role, &mut control)?;
        if role.control.as_ref() != Some(&control) {
            let at = now();
            store
                .set_role_control(&project, role_id, &control, at, confirmed_memory)
                .map_err(store_failure)?;
            role.control = Some(control);
            role.updated_at = timestamp(at);
            self.live_role_view(&store, &mut role);
            service.hub.publish(
                SubscriptionData::RoleUpdated { role: role.clone() },
                Some(project),
            );
        } else {
            self.live_role_view(&store, &mut role);
        }
        if let Some(checked) = &checked {
            service.approvals.consume(service, checked);
        }
        Ok(RoleResult { role })
    }

    pub(crate) fn start_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &StartArgs,
        named: bool,
    ) -> Result<JsonObject> {
        self.start_saved_role(service, store, receipt, args, named, None)
    }

    /// With `saved_role`, the start of the role a creation saved: that role for its first launch,
    /// or nothing. It never makes another role under the key.
    pub(crate) fn start_saved_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &StartArgs,
        named: bool,
        saved_role: Option<&str>,
    ) -> Result<JsonObject> {
        let choice = Choice::of(&receipt.request.principal, named, args.by_plan);
        let caller = crate::ipc::Caller::Owner;
        let mut attempt = StartAttempt {
            saved_role: saved_role.map(str::to_owned),
            ..StartAttempt::default()
        };
        self.start_role_choosing(
            service,
            store,
            receipt,
            &caller,
            args,
            None,
            choice,
            &mut attempt,
        )
        .map_err(|cause| attempt.finish_history_offer(service, store, cause))
    }

    pub(crate) fn start_role_as(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        caller: &crate::ipc::Caller,
        args: &StartArgs,
        approval_id: Option<&str>,
    ) -> Result<JsonObject> {
        self.start_role_request(service, store, receipt, caller, args, approval_id, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_role_request(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        caller: &crate::ipc::Caller,
        args: &StartArgs,
        approval_id: Option<&str>,
        held: Option<codex_task_start::Retry>,
    ) -> Result<JsonObject> {
        if !is_person(&receipt.request.principal) {
            if let Some(confirmation) = &args.confirm_unknown_limit {
                service
                    .accounts
                    .unknown_limits
                    .claim(receipt, args, confirmation)?;
            }
            if args.confirm_full_limit.is_some() {
                direct_launch_gates(receipt, args.confirm_full_limit.as_ref(), false, false)?;
            }
        }
        if crate::ipc::control::grants::asks_lead_promotion(&receipt.request.principal, args) {
            return self.promote_role(service, store, receipt, caller, args, approval_id);
        }
        let named = args.account_id.is_some()
            && args.confirm_full_limit.is_none()
            && args.confirm_unknown_limit.is_none();
        let choice = Choice::of(&receipt.request.principal, named, args.by_plan);
        let mut attempt = StartAttempt {
            held,
            ..StartAttempt::default()
        };
        if let Some(payer) = attempt
            .held
            .as_ref()
            .and_then(|held| held.confirmed_payer.clone())
        {
            attempt.pressed.keep_confirmed_payer(payer);
        }
        self.start_role_choosing(
            service,
            store,
            receipt,
            caller,
            args,
            approval_id,
            choice,
            &mut attempt,
        )
        .map_err(|cause| {
            // The held order has no live press to receive a new limit offer.
            let cause = if attempt.held.is_some() {
                cause
            } else {
                service
                    .accounts
                    .unknown_limits
                    .issue(service, store, receipt, args, cause)
            };
            attempt.finish_history_offer(service, store, cause)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn start_role_choosing(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        caller: &crate::ipc::Caller,
        args: &StartArgs,
        approval_id: Option<&str>,
        choice: Choice,
        attempt: &mut StartAttempt,
    ) -> Result<JsonObject> {
        let mut first = First::default();
        loop {
            attempt.codex_history = None;
            let rejected = attempt.excluded.len();
            let mut seen = None;
            let result = self.start_role_once(
                service,
                store,
                receipt,
                caller,
                args,
                approval_id,
                choice,
                &mut first,
                &mut seen,
                attempt,
            );
            if attempt.excluded.len() > rejected {
                continue;
            }
            // The chosen account was put on hold before the start was admitted, or the agent changed
            // while its client was asked: choose again.
            // Once admitted, the receipt has the outcome and a new start chooses.
            match result {
                Err(cause)
                    if matches!(
                        receipt.check(&*store.lock().expect("store poisoned")),
                        Ok(None)
                    ) =>
                {
                    let cause = self.refused_after_question(store, &mut first, seen, cause);
                    if !super::managed_plan::held_since_choice(&cause)
                        && !changed_while_asked(&cause)
                    {
                        return Err(if cause.code == ErrorCode::NoAccount {
                            attempt.first_refusal.take().unwrap_or(cause)
                        } else {
                            cause
                        });
                    }
                    #[cfg(test)]
                    self.pass_choice();
                }
                result => return result,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_role_once(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        caller: &crate::ipc::Caller,
        args: &StartArgs,
        approval_id: Option<&str>,
        choice: Choice,
        first: &mut First,
        // The agent as it was before the question under way.
        seen: &mut Option<Basis>,
        attempt: &mut StartAttempt,
    ) -> Result<JsonObject> {
        // A saved wizard role can be started by key, including on a project with a plan. A role that
        // has run already, or a start that names a client, a model or an account, is taken as asked.
        let saved;
        let plain = args.local.is_none()
            && args.account_id.is_none()
            && args.expect_account_id.is_none()
            && !args.by_plan
            && args.model.is_none()
            && args.effort.is_none()
            && args
                .client
                .is_none_or(|client| client == AccountClient::OpenCode2);
        let args = if plain {
            let db = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*db)? {
                return Ok(result);
            }
            let choice = db
                .roles(Some(&args.project_id), false)
                .map_err(store_failure)?
                .into_iter()
                .find(|role| role.key == args.role.key)
                .filter(|role| role.state == AdapterRoleState::NeverStarted)
                .and_then(|role| role.local);
            if let Some(mut local) = choice {
                local.id = None;
                local.context = None;
                saved = StartArgs {
                    client: Some(AccountClient::OpenCode2),
                    local: Some(local),
                    ..args.clone()
                };
                &saved
            } else {
                args
            }
        } else {
            args
        };
        local::validate(args)?;
        adoption::validate(args, &receipt.request.principal)?;
        if args.managed == Some(true)
            && let Some(client) = args.client
        {
            super::super::managed::check_launch_client(client, false)?;
        }
        if let Some(source) = &args.resume_past {
            past::owner(&receipt.request.principal)?;
            if args.client != Some(source.client)
                || args.resume_from_session.is_some()
                || args.cwd.is_some()
                || args.task.is_some()
            {
                return Err(invalid("/args/resume_past"));
            }
        }
        let resumes_plain = args.resume_from_session.is_some();
        if args.by_plan
            && (args.account_id.is_some() || resumes_plain || args.resume_past.is_some())
        {
            return Err(invalid("/args/by_plan"));
        }
        let gates = if let Some(confirmation) = &args.confirm_unknown_limit {
            if args.confirm_full_limit.is_some()
                || args.by_plan
                || args.local.is_some()
                || resumes_plain
                || args.resume_past.is_some()
                || args.account_id.is_none()
            {
                return Err(invalid(unknown_limit::POINTER));
            }
            Gates::PressedAtUnknown(service.accounts.unknown_limits.claim(
                receipt,
                args,
                confirmation,
            )?)
        } else {
            let gates = direct_launch_gates(
                receipt,
                args.confirm_full_limit.as_ref(),
                args.account_id.is_some() || args.expect_account_id.is_some(),
                args.by_plan,
            )?;
            if gates == Gates::Pressed
                && !resumes_plain
                && args.resume_past.is_none()
                && args.local.is_none()
            {
                if args.by_plan {
                    Gates::PressedByPlan
                } else {
                    Gates::PressedWithUnknown
                }
            } else {
                gates.without_unknown_confirmation()
            }
        };
        let agent = (args.project_id.as_str(), args.role.key.as_str());
        if let Some(result) = self.begin_press(store, receipt, agent, &mut attempt.press)? {
            return Ok(result);
        }
        let mut held_client = None;
        let mut unchecked = None;
        let pressed_charges = &mut attempt.pressed;
        let (managed_plan, chosen) = {
            let shared = store;
            let store = shared.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let project = role_project_record(&store, &args.project_id)?;
            // A resume uses the account observed in the plain terminal.
            if args.local.is_none()
                && args.account_id.is_none()
                && !resumes_plain
                && args.resume_past.is_none()
                && project.origin != ProjectOrigin::Sandbox
            {
                let plan = super::managed_plan::read(&store, &project.id)?;
                let role = store
                    .roles(Some(&project.id), false)
                    .map_err(store_failure)?
                    .into_iter()
                    .find(|role| role.key == args.role.key);
                if let Some(role) = &role {
                    // The question about extra charges below can take seconds.
                    let tab = role.terminal_id.as_ref();
                    let row = tab.and_then(|_| role_terminal(&store, role).ok());
                    *seen = Some(first.sees(self, &store, role, row.as_ref())?);
                }
                let had = role.as_ref().map(super::managed_plan::kind);
                let usual = role.as_ref().map(|role| role.client);
                // A person's start says itself whether they choose a client. Every other one that
                // names nothing stays on the client they chose before.
                if let Some(role) = &role
                    && plan.is_some()
                    && !args.client_chosen
                    && args.model.is_none()
                    && !is_person(&receipt.request.principal)
                {
                    held_client = super::managed_plan::chosen_client(&store, role)?;
                }
                let chosen = match role {
                    Some(role) if plan.is_some() && !args.by_plan => {
                        store.role_choice(&role.id).map_err(store_failure)?
                    }
                    _ => None,
                };
                // A named model belongs to its client, as on a relaunch: a choice on another
                // client waits for a start that can use it (accounts.md 3.4). So it does when the
                // caller chose the client.
                let bound = args.client_chosen || args.model.is_some();
                let bound = held_client.or(args.client.filter(|_| bound));
                let chosen =
                    chosen.filter(|(client, _)| bound.is_none_or(|bound| bound == *client));
                let mut plan = plan.filter(|_| chosen.is_none());
                if let Some(all) = plan.as_ref().filter(|plan| plan.plan.accounts.is_some()) {
                    let kind = start_kind(&store, caller, args, &receipt.request.principal, had)?;
                    let asker = super::managed_plan::Asker::of(&store, &receipt.request.principal)?;
                    let unchecked_account = |db: &Store| {
                        super::managed_plan::unchecked_account(
                            service,
                            db,
                            (&project.id, &all.plan),
                            kind,
                            (bound, args.client.or(usual)),
                            None,
                            &asker,
                        )
                    };
                    let mut store = store;
                    let cold = super::managed_plan::PressedCharges::cold_antigravity(
                        service, &store, &all.plan, bound,
                    )?;
                    if !cold.is_empty() {
                        drop(store);
                        pressed_charges.refresh_antigravity(service, &cold);
                        store = shared.lock().expect("store poisoned");
                        if let Some(result) = receipt.check(&*store)? {
                            return Ok(result);
                        }
                        if super::managed_plan::read(&store, &project.id)?.as_ref() != Some(all) {
                            return Err(super::managed_plan::changed());
                        }
                    }
                    loop {
                        unchecked = unchecked_account(&store)?;
                        // Confirmations check the shown account and payer in plan_launch
                        // before asking its limits.
                        if gates.confirmation_pointer().is_some()
                            || asker != super::managed_plan::Asker::Person
                        {
                            break;
                        }
                        let Some(target) = pressed_charges.unchecked_target(
                            service,
                            &store,
                            &project.id,
                            unchecked.as_ref(),
                        )?
                        else {
                            break;
                        };
                        let cwd = match &args.cwd {
                            Some(AdapterCwd::Worktree { worktree_id }) => Cwd::Worktree {
                                worktree_id: worktree_id.clone(),
                            },
                            _ => project_cwd(&project.id),
                        };
                        let location = role_location(service, &store, &project.id, &cwd)?;
                        drop(store);
                        pressed_charges.ask(service, target, location.cwd.as_path())?;
                        store = shared.lock().expect("store poisoned");
                        if let Some(result) = receipt.check(&*store)? {
                            return Ok(result);
                        }
                        if super::managed_plan::read(&store, &project.id)?.as_ref() != Some(all) {
                            return Err(super::managed_plan::changed());
                        }
                    }
                    if let Some((_, account)) = &unchecked {
                        if !args.by_plan || gates.offers_unknown_confirmation() {
                            super::managed_plan::refuse_ambiguous_full(
                                service,
                                &store,
                                (&project.id, &all.plan),
                                (kind, bound),
                                account,
                                gates,
                            )?;
                        }
                        plan = None;
                    }
                }
                (plan, chosen)
            } else {
                (None, None)
            }
        };
        let gates = if managed_plan.is_some() || unchecked.is_some() && args.by_plan {
            if let Some(pointer) = gates.confirmation_pointer() {
                return Err(invalid(pointer));
            }
            if gates.offers_unknown_confirmation() {
                Gates::PressedByPlan
            } else {
                gates.without_full_confirmation()
            }
        } else {
            gates
        };
        if args.by_plan && managed_plan.is_none() && unchecked.is_none() {
            return Err(route::no_plan());
        }
        // Only the plan or the person's account gives the client, and neither says whose a named
        // model is.
        if args.client.is_none() {
            if args.client_chosen || args.model.is_some() || args.account_id.is_some() {
                return Err(client_required(
                    "A model or an account needs its client named",
                ));
            }
            if managed_plan.is_none() && chosen.is_none() && unchecked.is_none() {
                return Err(client_required(
                    "Without an account plan in the project the start has to name a client",
                ));
            }
        }
        let within_client;
        let args = if let Some(client) = held_client {
            within_client = StartArgs {
                client: Some(client),
                client_chosen: true,
                ..args.clone()
            };
            &within_client
        } else {
            args
        };
        // The account the person chose for the role goes before the plan, as if they named it now.
        let own_account;
        let args = if let Some((client, account)) = &chosen {
            let levels = client.definition().capabilities.effort_options;
            let known = |effort: &String| levels.contains(&effort.as_str());
            if args.client != Some(*client) && !args.effort.as_ref().is_none_or(known) {
                return Err(invalid("/args/effort"));
            }
            own_account = StartArgs {
                client: Some(*client),
                account_id: Some(account.clone()),
                ..args.clone()
            };
            &own_account
        } else {
            args
        };
        // Nobody chose this account, so it is saved for the role as nobody's choice.
        let open_account;
        let args = if let Some((client, account)) = &unchecked {
            open_account = StartArgs {
                client: Some(*client),
                account_id: Some(account.clone()),
                ..args.clone()
            };
            &open_account
        } else {
            args
        };
        // Until the plan gives the client, a new role's record holds this one.
        let client = args.client.unwrap_or(AccountClient::ClaudeCode);
        if managed_plan.is_none() {
            // The launch runs the requested client, so its language refusal comes first here as it
            // does on a relaunch (control.md 4.1).
            refuse_profile_client(args.profile, client)?;
            if args.local.is_none() {
                crate::accounts::require_launch_available(client, "agent.start")?;
            }
        }
        if let Some(task) = &args.task {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let task = crate::tasks::chain::find(&store, caller, "agent.start", &task.task_id)?;
            if task.summary.project_id != args.project_id {
                return Err(crate::tasks::denied(caller, "agent.start", "outside_scope"));
            }
        }
        if managed_plan.is_none()
            && !resumes_plain
            && client == AccountClient::ClaudeCode
            && args.managed != Some(false)
        {
            let prepare = {
                let store = store.lock().expect("store poisoned");
                if let Some(result) = receipt.check(&*store)? {
                    return Ok(result);
                }
                let project = role_project_record(&store, &args.project_id)?;
                let existing = store
                    .roles(Some(&args.project_id), false)
                    .map_err(store_failure)?
                    .into_iter()
                    .find(|role| role.key == args.role.key && role.terminal_id.is_some());
                let prepare = if project.origin == ProjectOrigin::Sandbox {
                    false
                } else if args.managed == Some(true) {
                    true
                } else {
                    existing
                        .as_ref()
                        .map(|role| inherited_managed(&store, role))
                        .transpose()?
                        .unwrap_or(false)
                };
                // An agent whose tab is closed gets another one.
                if prepare
                    && let Some(role) = &existing
                    && let Ok(row) = role_terminal(&store, role)
                {
                    first.sees(self, &store, role, Some(&row))?;
                }
                prepare
            };
            // The charge questions are over. A download that fails says so itself.
            *seen = None;
            if prepare {
                attempt.press = None;
                managed_package::prepare(service)?;
                if let Some(result) = self.begin_press(store, receipt, agent, &mut attempt.press)? {
                    return Ok(result);
                }
            }
        }
        // Another start of the same agent waits for this one. One of another agent does not: the
        // project's order is given back while a client is asked.
        let operations = self.project_role_operations(&args.project_id);
        let own_turn = self.role_turn(&args.project_id, &args.role.key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        {
            let db = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*db)? {
                return Ok(result);
            }
            codex_task_start::check_held(&db, receipt, args, attempt.held.as_ref())?;
        }
        // The vendor read must finish before the project, repository or tab is locked.
        let antigravity = if client == AccountClient::Antigravity
            && managed_plan.is_none()
            && args.local.is_none()
            && !resumes_plain
            && args.resume_past.is_none()
            && route::asked_by_an_agent(&receipt.request.principal)
        {
            let account = {
                let store = store.lock().expect("store poisoned");
                if let Some(result) = receipt.check(&*store)? {
                    return Ok(result);
                }
                let principal = &receipt.request.principal;
                let existing = store
                    .roles(Some(&args.project_id), false)
                    .map_err(store_failure)?
                    .into_iter()
                    .find(|role| role.removed_at.is_none() && role.key == args.role.key);
                if !ApprovalRequest::for_receipt(&receipt.request, approval_id).outside() {
                    let principal = crate::ipc::control::grants::current_set(&store, principal)?;
                    crate::ipc::control::grants::start_scope(
                        &store,
                        &principal,
                        args,
                        existing.as_ref(),
                    )?;
                }
                check_pause(service, &store, principal, &args.project_id)?;
                if let Some(role) = &existing {
                    let row = role
                        .terminal_id
                        .as_ref()
                        .and_then(|_| role_terminal(&store, role).ok());
                    first.sees(self, &store, role, row.as_ref())?;
                }
                let resolve = ResolveArgs {
                    client,
                    account_id: args.account_id.clone(),
                    role_id: existing.map(|role| role.id),
                    project_id: Some(args.project_id.clone()),
                };
                selected_antigravity(&store, &resolve)?
            };
            AntigravityPreflight::read(service, account)?
        } else {
            None
        };
        let order = operations.lock().expect("role operations poisoned");
        let turn = repository_turn(service, store, &args.project_id)?;
        let past = args
            .resume_past
            .as_ref()
            .map(|source| {
                past::Selection::read(
                    service,
                    store,
                    &args.project_id,
                    source,
                    args.account_id.as_deref(),
                )
            })
            .transpose()?;
        let gates = if past.as_ref().is_some_and(past::Selection::moving) {
            if args.confirm_full_limit.is_some() {
                return Err(invalid("/args/confirm_full_limit"));
            }
            gates.without_full_confirmation()
        } else {
            gates
        };
        let past_cwd = past.as_ref().map(|selection| selection.cwd.clone());
        let staged_role = attempt
            .held
            .as_ref()
            .is_some_and(codex_task_start::Retry::staged);
        let held_retry = attempt.held.clone();
        let saved_id = attempt.saved_role.clone();
        let mut read = || -> Result<StartRead> {
            let scan = args.resume_from_session.as_ref().map(|request| {
                adoption::Scan::read(
                    self,
                    service,
                    &request.terminal_id,
                    request.expect_generation,
                )
            });
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(StartRead::Done(result));
            }
            codex_task_start::check_held(&store, receipt, args, held_retry.as_ref())?;
            let project = role_project_record(&store, &args.project_id)?;
            // The stored mode decides (core-ipc 15.4): a team project takes any role key.
            let mode = if past_cwd.is_some() {
                past::project_mode(&store, &args.project_id)?
            } else {
                store
                    .agent_mode(&args.project_id)
                    .map_err(store_failure)?
                    .ok_or_else(|| not_found("project", &args.project_id))?
            };
            let roles = store
                .roles(Some(&args.project_id), args.role.title.is_none())
                .map_err(store_failure)?;
            let principal = &receipt.request.principal;
            let has_role = roles.iter().any(|role| role.removed_at.is_none());
            let existing = roles
                .iter()
                .find(|role| role.removed_at.is_none() && role.key == args.role.key)
                .cloned();
            // A removal takes the same project role lock, so the last read holds until the launch.
            if let Some(saved) = &saved_id {
                let unlaunched = match existing.as_ref().filter(|role| role.id == *saved) {
                    Some(role) if role.terminal_id.is_some() => {
                        role_terminal(&store, role)?.generation == 0
                    }
                    found => found.is_some(),
                };
                if !unlaunched {
                    return Err(error(
                        ErrorCode::Conflict,
                        "The saved role no longer waits for its first start",
                        false,
                        json!({}),
                    ));
                }
            }
            let started_by = crate::ipc::control::grants::started_by(principal);
            if started_by != crate::wire::control::ControlStartedBy::Owner
                && !ApprovalRequest::for_receipt(&receipt.request, approval_id).outside()
            {
                let principal = crate::ipc::control::grants::current_set(&store, principal)?;
                crate::ipc::control::grants::start_scope(
                    &store,
                    &principal,
                    args,
                    existing.as_ref(),
                )?;
            }
            check_pause(service, &store, principal, &args.project_id)?;
            if mode == AdapterAgentMode::Single
                && existing.is_none()
                && (has_role || args.role.key != "agent")
            {
                return Err(error(
                    ErrorCode::SingleAgentProject,
                    "A single-agent project uses one role",
                    false,
                    json!({}),
                ));
            }
            let adoption = args
                .resume_from_session
                .as_ref()
                .zip(scan)
                .map(|(request, scan)| {
                    if existing.is_some() || project.origin == ProjectOrigin::Sandbox {
                        return Err(invalid("/args/resume_from_session"));
                    }
                    let source = adoption::Source::read(
                        self,
                        service,
                        &store,
                        &args.project_id,
                        scan,
                        "/args/resume_from_session/terminal_id",
                    )?;
                    source.expect(client, request.session_id.as_deref())?;
                    Ok(source)
                })
                .transpose()?;
            if let Some(role) = &existing {
                if let Some(control) = &args.control
                    && role
                        .control
                        .as_ref()
                        .is_some_and(|saved| saved.set != control.set)
                {
                    return Err(control_invalid("/args/control/set", "set_fixed"));
                }
                super::handovers::refuse(&store, &role.id)?;
            }
            let set = args.control.as_ref().map_or_else(
                || match started_by {
                    crate::wire::control::ControlStartedBy::Owner => {
                        ControlSet::for_owner_key(&args.role.key)
                    }
                    _ => ControlSet::Worker,
                },
                |control| control.set,
            );
            if existing.is_none() && mode == AdapterAgentMode::Single && set != ControlSet::Agent {
                return Err(control_invalid("/args/control/set", "single_agent_project"));
            }
            if existing.is_none()
                && let Some(title) = &args.role.title
                && let Some(taken) = roles.iter().find(|role| {
                    role.removed_at.is_none()
                        && role.legacy_title.is_some()
                        && same_title(role.shown_title(), title)
                })
            {
                return Err(error(
                    ErrorCode::Conflict,
                    "A role already uses this displayed title",
                    false,
                    json!({"reason": "role_title_taken", "key": taken.key,
                        "title": taken.shown_title()}),
                ));
            }
            if let Some(role) = &existing {
                crate::ipc::control::grants::sandbox_preference(
                    &store,
                    principal,
                    "agent.start",
                    role,
                    args.sandbox,
                )?;
            }
            let previous = existing
                .as_ref()
                .filter(|role| role.terminal_id.is_some())
                .map(|role| role_terminal(&store, role))
                .transpose()?;
            // A role whose move runs starts nothing else, even when its
            // source generation has already ended (accounts.md 5.4).
            if let Some(row) = &previous {
                let session = self.session(row)?;
                super::moves::refuse_moving(&session)?;
            }
            if previous
                .as_ref()
                .is_some_and(|row| matches!(row.state, State::Starting | State::Running))
            {
                return Err(error(
                    ErrorCode::RoleRunning,
                    "The role is still running",
                    false,
                    json!({}),
                ));
            }
            let cwd = match &args.cwd {
                Some(AdapterCwd::Worktree { worktree_id }) => Cwd::Worktree {
                    worktree_id: worktree_id.clone(),
                },
                Some(AdapterCwd::Project) => project_cwd(&args.project_id),
                None => previous
                    .as_ref()
                    .map_or_else(|| project_cwd(&args.project_id), role_cwd),
            };
            let cwd = adoption.as_ref().map_or(&cwd, |source| &source.cwd);
            let cwd = past_cwd.as_ref().unwrap_or(cwd);
            let location = role_location(service, &store, &args.project_id, cwd)?;
            let at = now();
            let saved_role = existing.is_some();
            let registered_role = saved_role && !staged_role;
            // A role a creation wrote starts with its stored first prompt unless the request
            // brings its own (core-ipc 13.4). The prompt stays as the role's brief afterwards
            // (core-ipc 15.4, 16.6), so only a role that never started takes it.
            let stored_prompt = match &existing {
                Some(role)
                    if role.first_prompt_set == Some(true)
                        && role.state == AdapterRoleState::NeverStarted
                        && past_cwd.is_none()
                        && args.prompt.is_none() =>
                {
                    store
                        .first_prompt(&role.id)
                        .map_err(store_failure)?
                        .map(|text| crate::agents::introductions::team(&text).into_owned())
                }
                _ => None,
            };
            let role = existing.unwrap_or_else(|| AdapterRole {
                refused_starts: Vec::new(),
                local: None,
                sandbox: None,
                sandbox_by: None,
                profile: None,
                id: Uuid::now_v7().to_string(),
                project_id: args.project_id.clone(),
                key: args.role.key.clone(),
                title: args.role.title.clone().unwrap_or_else(|| {
                    generated_title(set, principal.kind == PrincipalKind::Role, &roles)
                }),
                legacy_title: None,
                client,
                model: None,
                effort: None,
                worktree_id: None,
                terminal_id: None,
                session: None,
                history: Vec::new(),
                state: AdapterRoleState::NeverStarted,
                usage: None,
                created_at: timestamp(at),
                updated_at: timestamp(at),
                removed_at: None,
                standing: None,
                first_prompt_set: None,
                handover: None,
                control: Some(ControlRole {
                    started_by,
                    ..ControlRole::owner(set)
                }),
                recovery: None,
                unread_mail: false,
                unread_mail_count: None,
            });
            let preference = crate::ipc::control::grants::sandbox_preference(
                &store,
                principal,
                "agent.start",
                &role,
                args.sandbox,
            )?;
            if approval_id.is_none() {
                sandbox_preflight(
                    service,
                    preference.mode,
                    &store,
                    location.worktree.as_deref(),
                )?;
            }
            let previous = adoption
                .as_ref()
                .map(|source| source.row.clone())
                .or(previous);
            let row = match previous {
                Some(row) => row,
                None => new_tab(
                    &store,
                    &role,
                    &location,
                    args.size.unwrap_or(DEFAULT_SIZE),
                    at,
                )?,
            };
            let mut basis = Basis::read(self, &store, &role, &row, &location, registered_role)?;
            basis.saved_role = saved_role;
            first.holds(&basis)?;
            if !is_person(principal)
                && approval_id.is_none()
                && args.task.is_none()
                && registered_role
                && store
                    .person_stop(&role.id)
                    .map_err(store_failure)?
                    .is_some()
            {
                return Err(person_stop_refusal(&role));
            }
            Ok(StartRead::Goes(Box::new(StartFacts {
                role,
                row,
                location,
                registered_role,
                project,
                stored_prompt,
                adoption,
                basis,
            })))
        };
        let StartFacts {
            mut role,
            row,
            location,
            registered_role,
            project,
            stored_prompt,
            adoption,
            basis,
        } = match read()? {
            StartRead::Done(result) => return Ok(result),
            StartRead::Goes(facts) => *facts,
        };
        *seen = Some(basis);
        drop(turn);
        drop(order);
        let was_local = role.local.is_some();
        role.local = args
            .local
            .as_ref()
            .map(|input| local::destination(input, role.local.as_ref()))
            .transpose()?;
        // A role that leaves its server takes nothing of it to an account.
        if was_local && role.local.is_none() {
            role.model = None;
            role.effort = None;
        }
        if let Some(local) = &role.local {
            role.client = client;
            role.model = Some(local::model(local)?);
            role.effort = None;
        }
        let mut launch_mode = if resumes_plain {
            Some(false)
        } else {
            args.managed
        };
        let account_pick = if let Some(plan) = managed_plan {
            use crate::pick::ReviewInput;
            use crate::wire::tasks::{TaskDispatchPurpose, TaskSubject, TaskSubjectRef};
            let mut kind = super::managed_plan::kind(&role);
            let mut risk = None;
            let offered = args
                .task
                .as_ref()
                .map(|task_args| {
                    let db = store.lock().expect("store poisoned");
                    let task =
                        crate::tasks::chain::find(&db, caller, "agent.start", &task_args.task_id)?;
                    risk = (task.summary.strictness.as_ref())
                        .and_then(|held| strictness::risk(task.summary.kind, held.step));
                    if task_args.purpose != TaskDispatchPurpose::Review {
                        if kind != crate::pick::Kind::Standing {
                            kind = super::managed_plan::task_kind(task.summary.kind);
                        }
                        return Ok(None);
                    }
                    kind = crate::pick::Kind::Review;
                    let subject = if let Some(head) = &task.summary.head {
                        TaskSubjectRef::Commit { head: head.clone() }
                    } else if let Some(TaskSubject::Report { report_id, .. }) =
                        crate::tasks::returns::report_subject(&db, &task)?
                    {
                        TaskSubjectRef::Report { report_id }
                    } else {
                        return Err(error(
                            ErrorCode::Conflict,
                            "A managed review start needs an offered subject",
                            false,
                            json!({"reason": "review_subject_required"}),
                        ));
                    };
                    Ok(Some(ReviewInput {
                        review_part: task_args.review_part.clone(),
                        continuing: false,
                        task_id: task_args.task_id.clone(),
                        reviewer: TaskHolder::Role {
                            role_id: role.id.clone(),
                        },
                        subject,
                        same_maker: None,
                        excluded_makers: Vec::new(),
                    }))
                })
                .transpose()?
                .flatten();
            let model = args.model.as_deref();
            let named = args.effort.as_deref();
            let effort = super::managed_plan::asked_effort(&role, client, model, named)?;
            let mut request = super::managed_plan::named_start(
                &project.id,
                kind,
                role.session.is_none(),
                super::managed_plan::Asks {
                    client,
                    client_chosen: args.client_chosen,
                    model,
                    effort,
                },
            );
            request.risk = risk;
            let asked = {
                let task = args.task.as_ref().map(|task| task.task_id.as_str());
                let db = store.lock().expect("store poisoned");
                Asked::by(
                    &db,
                    &receipt.request.principal,
                    receipt.request.op_id,
                    &role,
                )?
                .at(location.worktree.as_deref(), task)
            };
            let asker = {
                let db = store.lock().expect("store poisoned");
                super::managed_plan::Asker::of(&db, &receipt.request.principal)?
            };
            let principal = &receipt.request.principal;
            if registered_role && !is_person(principal) && !by_core(principal) {
                let db = store.lock().expect("store poisoned");
                let stop = db.person_stop(&role.id).map_err(store_failure)?;
                if stop.is_some()
                    && let Some(args) = &args.task
                {
                    use crate::tasks::{chain, record};
                    let task = chain::find(&db, caller, "agent.start", &args.task_id)?;
                    chain::planner_in_chain(&db, caller, "agent.start", &task)?;
                    if task.summary.project_id != role.project_id {
                        return Err(crate::tasks::denied(caller, "agent.start", "outside_scope"));
                    }
                    record::require_open(&task)?;
                }
                drop(db);
                let _ = person_stop::release_for_stop(service, &role, receipt, approval_id, stop)?;
            }
            let cwd = location.cwd.as_path();
            let mut excluded = attempt.excluded.clone();
            let mut unanswered = None;
            let by_person = super::managed_plan::is_person(&receipt.request.principal);
            let mut walk = super::managed_plan::Walk::begins(service, !by_person);
            let mut token = super::managed_plan::TokenQuestion::default();
            let pick = loop {
                token.within(&walk);
                let choice = (
                    asker.clone(),
                    excluded.clone(),
                    asked.clone(),
                    if args.by_plan {
                        Gates::PressedByPlan
                    } else {
                        Gates::PressedWithUnknown
                    },
                    &mut *pressed_charges,
                    &mut token,
                );
                let (plan, request, offered) = (plan.clone(), request.clone(), offered.clone());
                let pick = match super::managed_plan::choose_asked(
                    service, store, plan, request, offered, cwd, choice,
                ) {
                    Ok(pick) => pick,
                    // The refusal is the reason to ask the client once more.
                    Err(_) if token.is_open() => {
                        token.ask(service, cwd)?;
                        continue;
                    }
                    Err(cause) => return Err(unanswered.unwrap_or(cause)),
                };
                if by_person || pick.on_named_plan() {
                    break pick;
                }
                let id = pick.selected.account_id.clone();
                if walk.over() {
                    let silent = || super::managed_plan::payer_unanswered(&id);
                    return Err(unanswered.unwrap_or_else(silent));
                }
                match super::managed_plan::check_unpressed(service, store, &pick, cwd) {
                    Ok(()) => break pick,
                    Err(cause) if cause.code != ErrorCode::NoMoveTarget => return Err(cause),
                    Err(cause) => {
                        if crate::accounts::moves::no_answer(&cause) {
                            unanswered = Some(super::managed_plan::payer_unanswered(&id));
                        }
                        excluded.insert(id);
                    }
                }
            };
            pick.apply(&mut role);
            if role.client != client {
                if args.managed == Some(true) {
                    super::super::managed::check_launch_client(role.client, false)?;
                }
                launch_mode = None;
            }
            if role.client == AccountClient::ClaudeCode
                && launch_mode != Some(false)
                && (launch_mode == Some(true)
                    || (role.terminal_id.is_some()
                        && inherited_managed(&store.lock().expect("store poisoned"), &role)?))
            {
                managed_package::prepare(service)?;
            }
            Some(pick)
        } else {
            let (model, effort) = adoption.as_ref().map_or_else(
                || (args.model.clone(), args.effort.clone()),
                adoption::Source::preferences,
            );
            select_client(&mut role, client, model, effort);
            None
        };
        refuse_profile_client(args.profile, role.client)?;
        let new_profile = if registered_role {
            None
        } else {
            service.new_role_profile(role.client, args.profile)
        };
        role.profile = role.profile.or(new_profile);
        role.patch_profile(args.profile);
        let account_id = account_pick
            .as_ref()
            .map(|pick| pick.selected.account_id.clone())
            .or_else(|| adoption.as_ref().map(|source| source.account_id.clone()))
            .or_else(|| args.account_id.clone())
            .or_else(|| past.as_ref().and_then(|s| s.account_id.clone()));
        if let Some(selection) = &past {
            selection.prepare(
                service,
                &project.id,
                &role.id,
                role.permission(),
                location.cwd.as_path(),
            )?;
        }
        if let Some(id) = &args.refusal_id {
            let store = store.lock().expect("store poisoned");
            crate::ipc::dispatch::refused_starts::check_admission(
                &store,
                id,
                args.task.as_ref().map(|task| task.task_id.as_str()),
            )?;
        }
        let mut task_start = args
            .task
            .as_ref()
            .map(|args| {
                use crate::tasks::{chain, returns};
                use crate::wire::tasks::TaskDispatchPurpose;
                let (mut task, checkout) = {
                    let store = store.lock().expect("store poisoned");
                    let task = chain::find(&store, caller, "agent.start", &args.task_id)?;
                    chain::planner_in_chain(&store, caller, "agent.start", &task)?;
                    if task.summary.project_id != role.project_id {
                        return Err(crate::tasks::denied(caller, "agent.start", "outside_scope"));
                    }
                    let checkout = returns::Checkout::load(&store, &task, None)?;
                    (task, checkout)
                };
                let subject = if args.purpose == TaskDispatchPurpose::Review {
                    if let Some(head) = &task.summary.head {
                        let checkout = checkout.as_ref().ok_or_else(returns::git_unavailable)?;
                        returns::check_tip(head, &checkout.tip(service)?)?;
                        Some(crate::wire::tasks::TaskSubject::Commit {
                            base: checkout.base(service, head)?,
                            head: head.clone(),
                        })
                    } else {
                        let store = store.lock().expect("store poisoned");
                        returns::report_subject(&store, &task)?
                    }
                } else {
                    None
                };
                let review_manifest = args
                    .review_part
                    .as_ref()
                    .map(|_| {
                        crate::tasks::review_parts::manifest(
                            service,
                            checkout.as_ref(),
                            subject.as_ref(),
                        )
                    })
                    .transpose()?;
                let review_pool =
                    if args.purpose == TaskDispatchPurpose::Review && args.same_maker.is_some() {
                        let holder = crate::wire::tasks::TaskHolder::Role {
                            role_id: role.id.clone(),
                        };
                        let authors = {
                            use crate::tasks::{independence::Authors, reviews};
                            let store = store.lock().expect("store poisoned");
                            let list = chain::assignments(&store, &task)?;
                            let policy = reviews::policy(&store, &task)?;
                            (reviews::ReviewDispatch {
                                to: &holder,
                                role: Some(&role),
                                same_maker: args.same_maker.as_ref(),
                                pool: None,
                            })
                            .needs_pool(&policy, &list)
                            .then(|| Authors::new(&list).vendors)
                        };
                        authors
                            .map(|authors| {
                                crate::tasks::independence::Pool::read(
                                    service,
                                    &receipt.request.principal,
                                    &task,
                                    &authors,
                                )
                            })
                            .transpose()?
                    } else {
                        None
                    };
                let mut proposed = row.clone();
                proposed.worktree_id.clone_from(&location.worktree);
                let checks = strictness::checks_of_task(service, store, &args.task_id);
                let store = store.lock().expect("store poisoned");
                let planned = task_dispatch_for_start(
                    &store,
                    caller,
                    args,
                    &mut task,
                    &role,
                    &proposed,
                    subject.clone(),
                    review_pool.as_ref(),
                    review_manifest.as_ref(),
                    checks,
                )?;
                Ok::<_, Failure>(TaskStart {
                    caller: caller.clone(),
                    args: args.clone(),
                    subject,
                    prompt: planned.prompt,
                    review_pool,
                    review_manifest,
                    checks,
                    queued: None,
                    carried: false,
                })
            })
            .transpose()?;
        let person_stop_release =
            person_stop::release_for_request(service, store, &role, receipt, approval_id)?;
        let mut task_prompt = task_start.as_ref().map(|task| {
            args.prompt.as_ref().map_or_else(
                || task.prompt.clone(),
                |prompt| format!("{}\n{prompt}", task.prompt),
            )
        });
        if person_stop_release.is_some()
            && task_start.is_none()
            && let Some((start, brief)) =
                self.waiting_letter(service, store, (&row, &role), true)?
        {
            task_start = Some(start);
            task_prompt = Some(with_start_message(brief, args.prompt.as_deref()));
        }
        if let Some((client, account)) = &chosen {
            if route::asks_confirmed_payer(*client, gates) {
                route::shown(args.expect_account_id.as_deref(), Some(account))?;
                pressed_charges.check_confirmed_payer(
                    service,
                    store,
                    (*client, account),
                    location.cwd.as_path(),
                    gates,
                )?;
            }
            let role = (project.id.as_str(), role.id.as_str());
            let (to, prior_read) = (
                (*client, account.as_str()),
                antigravity.as_ref().map_or_else(
                    || pressed_charges.gate_read(account),
                    AntigravityPreflight::launch_read,
                ),
            );
            if route::check_choice(service, store, role, to, gates, prior_read)? {
                pressed_charges.note_gate_read(account);
            }
        }
        let limit_check = match account_id.as_deref() {
            Some(id) => pressed_charges.gate_read(id),
            None => pressed_charges.check(None),
        };
        // Check an agent's authority before contacting the chosen server or reading its key.
        if role.local.is_some() && !is_person(&receipt.request.principal) {
            let approval = LaunchApproval {
                request: ApprovalRequest::for_receipt(&receipt.request, approval_id),
                principal: receipt.request.principal.clone(),
                op: receipt.request.op.clone(),
                sandbox_override: args.sandbox,
                selection: None,
                session: None,
                payer: PayerAsked::ELSEWHERE,
                unnamed: false,
                new_role: !registered_role,
                managed: false,
                prompt: task_prompt
                    .clone()
                    .or_else(|| args.prompt.clone())
                    .or_else(|| stored_prompt.clone()),
                same_maker: task_start.as_ref().and_then(|start| {
                    let asked = start.args.same_maker.as_ref()?;
                    Some((start.args.task_id.clone(), asked.why.clone()))
                }),
                checked: None,
            };
            let db = store.lock().expect("store poisoned");
            let mut proposed = row.clone();
            proposed.worktree_id.clone_from(&location.worktree);
            let terms = approval.terms(service, &db, &role, &proposed)?;
            service
                .approvals
                .check(service, &db, &approval.request, terms)?;
        }
        let resume = adoption
            .as_ref()
            .and_then(|source| source.binding.as_ref())
            .or_else(|| past.as_ref().map(|source| &source.binding));
        attempt.codex_history = resume
            .filter(|binding| binding.client == AccountClient::Codex)
            .and_then(|binding| {
                let account = adoption
                    .as_ref()
                    .map(|source| source.account_id.as_str())
                    .or_else(|| args.resume_past.as_ref()?.account_id.as_deref())?;
                Some(CodexHistory::on_account(
                    account.to_owned(),
                    binding.id.clone()?,
                    location.cwd.as_path().to_owned(),
                    false,
                ))
            });
        let mut launch = plan_launch(
            service,
            role,
            row,
            location,
            &project,
            LaunchOptions {
                managed: launch_mode,
                account_id: account_id.as_deref(),
                registered_role,
                prompt: task_prompt
                    .as_deref()
                    .or(args.prompt.as_deref())
                    .or(stored_prompt.as_deref()),
                mail: if !is_person(&receipt.request.principal) {
                    LaunchMail::WithPrompt
                } else if task_start.is_none() && resume.is_none() {
                    LaunchMail::OwnerAssignment
                } else {
                    LaunchMail::FirstPrompt
                },
                resume,
                gated: true,
                gates_judged: false,
                start_bound: crate::accounts::gate::start_bound::StartBound::Open,
                limit_check: Some(gate::StartLimitCheck {
                    person_named_account: is_person(&receipt.request.principal)
                        .then_some(args.account_id.as_deref())
                        .flatten(),
                    ..antigravity
                        .as_ref()
                        .map_or(limit_check, AntigravityPreflight::launch_read)
                }),
                gates: (account_pick.as_ref()).map_or(gates, |pick| pick.gates(gates)),
                codex_rights: None,
            },
            past.as_ref(),
            task_start.as_ref().map(|task| &task.args),
            None,
            None,
            Some((pressed_charges, args.expect_account_id.as_deref())),
        )?;
        route::shown(
            args.expect_account_id.as_deref(),
            launch.account.as_ref().map(|row| row.account_id.as_str()),
        )?;
        launch.choice = if args.local.is_some() {
            Choice::Plan
        } else {
            choice
        };
        if past.is_none() && !resumes_plain {
            let principal = &receipt.request.principal;
            launch.client_choice = Choice::of(principal, args.client_chosen, !args.client_chosen);
        }
        launch.saves_account = chosen.is_none()
            && unchecked.is_none()
            && args.confirm_full_limit.is_none()
            && args.confirm_unknown_limit.is_none()
            && launch.role.local.is_none();
        launch.non_metered = past.as_ref().is_some_and(past::Selection::moving);
        launch.unnamed = unchecked.is_some() || (account_id.is_none() && past.is_none());
        launch.past = past;
        if let Some(pick) = account_pick {
            let account = pick.recheck(service, &store.lock().expect("store poisoned"), None)?;
            attempt.pin(
                service,
                &pick,
                &account,
                &mut launch.plan,
                args.expect_account_id.is_none(),
            )?;
            launch.saves_account = false;
            launch.non_metered = true;
            launch.account_pick = Some(Arc::new(pick));
        }
        launch.task_start = task_start;
        launch.person_stop_release = person_stop_release;
        launch.refusal_id.clone_from(&args.refusal_id);
        launch.save_profile = args.profile;
        launch.new_profile = new_profile;
        launch.sandbox_override = args.sandbox;
        // The choice by the plan has asked it for each account that it tried.
        let asked = launch.account_pick.is_some();
        let payer = match antigravity {
            Some(preflight) => preflight.payer(service, &mut launch, PayerApproval::NamedStart)?,
            None => launch.ask_payer(service, store, &receipt.request.principal, asked)?,
        };
        launch.approval = Some(
            launch.approval_check(
                receipt,
                approval_id,
                account_id,
                registered_role,
                task_prompt
                    .or_else(|| args.prompt.clone())
                    .or(stored_prompt),
                payer,
            ),
        );
        let hook_wait = codex_task_start::check(service, store, &launch, attempt.held.as_ref())?;
        let _order = operations.lock().expect("role operations poisoned");
        let before = seen.take();
        let turn = repository_turn(service, store, &args.project_id)?;
        let adoption = match read()? {
            StartRead::Done(result) => return Ok(result),
            StartRead::Goes(facts) => {
                if let Some(before) = before {
                    before.stands(&facts.basis)?;
                }
                if facts.row.generation == 0 {
                    // Another agent can have got a tab meanwhile.
                    launch.row.position = facts.row.position;
                }
                facts.adoption
            }
        };
        if let Some(wait) = hook_wait {
            return self.hold_codex_task_start(
                service,
                store,
                receipt,
                args,
                approval_id,
                &launch,
                registered_role,
                wait,
            );
        }
        let session = self.session(&launch.row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let result = if let Some(source) = adoption {
            self.adopt_session((service, store), receipt, &session, (launch, turn), source)
        } else {
            self.launch_role(
                service,
                store,
                Some(receipt),
                &session,
                (launch, turn),
                false,
            )
        }?;
        crate::projects::create::fault::point("start_before_answer");
        Ok(result)
    }

    pub(crate) fn relaunch_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &RelaunchArgs,
        approval_id: Option<&str>,
    ) -> Result<JsonObject> {
        if args.read_mail.is_some() {
            read_mail::check_request(receipt, args)?;
        }
        let mut first = First::default();
        let mut attempt = StartAttempt::default();
        loop {
            attempt.codex_history = None;
            let rejected = attempt.excluded.len();
            let mut seen = None;
            let result = self.relaunch_role_with(
                service,
                store,
                receipt,
                args,
                approval_id,
                None,
                &mut first,
                &mut seen,
                &mut attempt,
            );
            if attempt.excluded.len() > rejected {
                continue;
            }
            // As on a first start (`start_role_choosing`).
            match result {
                Err(cause)
                    if matches!(
                        receipt.check(&*store.lock().expect("store poisoned")),
                        Ok(None)
                    ) =>
                {
                    let cause = self.refused_after_question(store, &mut first, seen, cause);
                    if !changed_while_asked(&cause) {
                        let cause = if cause.code == ErrorCode::NoAccount {
                            attempt.first_refusal.take().unwrap_or(cause)
                        } else {
                            cause
                        };
                        let cause = service
                            .accounts
                            .unknown_limits
                            .issue(service, store, receipt, args, cause);
                        return Err(attempt.finish_history_offer(service, store, cause));
                    }
                    #[cfg(test)]
                    self.pass_choice();
                }
                result => return result,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn relaunch_role_with(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &RelaunchArgs,
        approval_id: Option<&str>,
        promotion: Option<promotion::Promotion<'_>>,
        first: &mut First,
        seen: &mut Option<Basis>,
        attempt: &mut StartAttempt,
    ) -> Result<JsonObject> {
        let reads_mail = args.read_mail.is_some();
        let pressed = &mut attempt.pressed;
        let gates = if let Some(confirmation) = &args.confirm_unknown_limit {
            if args.confirm_full_limit.is_some()
                || args.by_plan
                || args.local.is_some()
                || args.handover.is_some()
                || args.recovery_revision.is_some()
                || promotion.is_some()
            {
                return Err(invalid(unknown_limit::POINTER));
            }
            Gates::PressedAtUnknown(service.accounts.unknown_limits.claim(
                receipt,
                args,
                confirmation,
            )?)
        } else {
            let gates = direct_launch_gates(
                receipt,
                args.confirm_full_limit.as_ref(),
                args.account_id.is_some()
                    || args.expect_account_id.is_some()
                    || args.go_on.is_some(),
                args.by_plan || args.handover.is_some() || args.recovery_revision.is_some(),
            )?;
            if gates == Gates::Pressed
                && args.handover.is_none()
                && args.local.is_none()
                && promotion.is_none()
            {
                if args.by_plan {
                    Gates::PressedByPlan
                } else {
                    Gates::PressedWithUnknown
                }
            } else if args.by_plan {
                gates.without_full_confirmation()
            } else {
                gates.without_unknown_confirmation()
            }
        };
        // recovery.md: an integrated duty's recovery request goes through the
        // recovery admission of the role's open episode, never this relaunch.
        if let Some(revision) = args.recovery_revision {
            if args.sandbox.is_some() || args.profile.is_some() {
                return Err(crate::ipc::control::grants::denied(
                    receipt.request.principal.set,
                    "agent.relaunch",
                    "not_in_set",
                ));
            }
            return crate::supervisor::duty::duty_relaunch(service, store, receipt, args, revision);
        }
        refuse_go_on_arguments(args)?;
        refuse_handover_arguments(args)?;
        if args.local.is_some()
            && (args.handover.is_none()
                || args.by_plan
                || args.account_id.is_some()
                || args.expect_account_id.is_some()
                || args.model.is_some()
                || args.effort.is_some()
                || args.client != Some(AccountClient::OpenCode2))
        {
            return Err(local::selection());
        }
        // Nobody pressed: the core restarts a role that stands after its limit has reset.
        let core = by_core(&receipt.request.principal);
        let (project, key, prepare, antigravity_account, stopped, dialogue_resume) = {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let principal = &receipt.request.principal;
            crate::ipc::control::grants::check_role_mutation(
                &store,
                principal,
                "agent.relaunch",
                &args.role_id,
            )?;
            let role = live_role(&store, &args.role_id)?;
            if args.handover.is_none()
                && promotion.is_none()
                && !is_person(principal)
                && approval_id.is_none()
                && store
                    .person_stop(&role.id)
                    .map_err(store_failure)?
                    .is_some()
            {
                let row = role_terminal(&store, &role)?;
                expect_generation(row.generation, Some(args.expect_generation))?;
                crate::supervisor::duty::check_relaunch(
                    &store,
                    principal,
                    &role.id,
                    args.recovery_revision,
                    args.session == AdapterSessionMode::Resume,
                )?;
                crate::ipc::control::grants::sandbox_preference(
                    &store,
                    principal,
                    "agent.relaunch",
                    &role,
                    args.sandbox,
                )?;
                first.sees(self, &store, &role, Some(&row))?;
                return Err(person_stop_refusal(&role));
            }
            if role.local.is_some()
                && args.handover.is_none()
                && (args.account_id.is_some()
                    || args.by_plan
                    || args.expect_account_id.is_some()
                    || args.model.is_some()
                    || args.effort.is_some()
                    || args.go_on.is_some()
                    || args
                        .client
                        .is_some_and(|client| client != AccountClient::OpenCode2)
                    || core)
            {
                return Err(local::selection());
            }
            let client = args
                .client
                .or_else(|| {
                    role.session
                        .as_ref()
                        .filter(|_| args.session == AdapterSessionMode::Resume)
                        .map(|session| session.client)
                })
                .unwrap_or(role.client);
            refuse_profile_client(args.profile, client)?;
            let dialogue_resume = client == AccountClient::ClaudeCode
                && is_person(&receipt.request.principal)
                && promotion.is_none()
                && dialogue_mode::requested(args)
                && role_project_record(&store, &role.project_id)?.origin != ProjectOrigin::Sandbox;
            if dialogue_resume
                && args
                    .wait_ms
                    .is_some_and(|wait| wait > dialogue_mode::MAX_WAIT_MS)
            {
                return Err(invalid("/args/wait_ms"));
            }
            let prepare = !reads_mail
                && client == AccountClient::ClaudeCode
                && args.managed != Some(false)
                && (dialogue_resume
                    || role_project_record(&store, &role.project_id)?.origin
                        != ProjectOrigin::Sandbox)
                && (args.managed == Some(true) || inherited_managed(&store, &role)?);
            let prepare = if prepare {
                crate::ipc::control::grants::check_role_mutation(
                    &store,
                    &receipt.request.principal,
                    "agent.relaunch",
                    &args.role_id,
                )?;
                let row = role_terminal(&store, &role)?;
                relaunch_generation(&store, &role, &row, args)?;
                first.sees(self, &store, &role, Some(&row))?;
                Some(row)
            } else {
                None
            };
            let mut stopped = None;
            if args.handover.is_none()
                && promotion.is_none()
                && !core
                && !is_person(principal)
                && approval_id.is_some()
                && let Some(stop) = store.person_stop(&role.id).map_err(store_failure)?
            {
                let (role, row, _, _) = relaunchable(service, &store, receipt, args, approval_id)?;
                first.sees(self, &store, &role, Some(&row))?;
                let session = self.session(&row)?;
                super::moves::refuse_moving(&session)?;
                if args.by_plan && args.account_id.is_some() {
                    return Err(invalid("/args/by_plan"));
                }
                stopped = Some((role, stop));
            }
            let can_preflight = args.handover.is_none()
                && !is_person(&receipt.request.principal)
                && (!args.by_plan || args.session == AdapterSessionMode::Resume);
            let saved = if can_preflight
                && args.session == AdapterSessionMode::New
                && args.account_id.is_none()
                && route::concerns(&store, args)?
            {
                route::Press::relaunch(service, &store, receipt, args, gates)?
            } else {
                None
            };
            let saved = saved.as_ref().and_then(route::Press::new_choice);
            let antigravity_account = if can_preflight
                && saved.map_or(client, |(client, _)| client) == AccountClient::Antigravity
            {
                let (role, row, binding, _) =
                    relaunchable(service, &store, receipt, args, approval_id)?;
                first.sees(self, &store, &role, Some(&row))?;
                let account_id = if args.account_id.is_some() {
                    args.account_id.clone()
                } else if let Some(binding) = &binding {
                    resume_source(&store, &row, binding)?
                } else {
                    saved.map(|(_, id)| id.to_owned())
                };
                // A registered resume follows its own session; unregistered resumes use no account.
                if binding.is_some() && account_id.is_none() {
                    None
                } else {
                    selected_antigravity(
                        &store,
                        &ResolveArgs {
                            client: AccountClient::Antigravity,
                            account_id,
                            role_id: Some(role.id),
                            project_id: Some(role.project_id),
                        },
                    )?
                }
            } else {
                None
            };
            (
                role.project_id,
                role.key,
                prepare,
                antigravity_account,
                stopped,
                dialogue_resume,
            )
        };
        if let Some((role, stop)) = stopped {
            let _ =
                person_stop::release_for_stop(service, &role, receipt, approval_id, Some(stop))?;
        }
        if let Some(row) = &prepare {
            super::super::managed::prepare_restart(service, store, row)?;
        }
        if let Some(request) = &args.handover {
            if prepare.is_some() {
                let store = store.lock().expect("store poisoned");
                if let Some(result) = receipt.check(&*store)? {
                    return Ok(result);
                }
                let role = live_role(&store, &args.role_id)?;
                first.sees(self, &store, &role, Some(&role_terminal(&store, &role)?))?;
            }
            return self.relaunch_handover(service, store, receipt, args, request);
        }
        // As on a first start: only the agent's own turn is kept while a client is asked.
        let agent = (project.as_str(), key.as_str());
        if let Some(result) = self.begin_press(store, receipt, agent, &mut attempt.press)? {
            return Ok(result);
        }
        let operations = self.project_role_operations(&project);
        let own_turn = self.role_turn(&project, &key);
        let _own_turn = own_turn.lock().expect("role turn poisoned");
        let antigravity = match antigravity_account {
            Some(account) => {
                let id = account.account.id.clone();
                if let Some(preflight) = attempt.antigravity.get(&id) {
                    Some(Arc::clone(preflight))
                } else {
                    let preflight =
                        AntigravityPreflight::read(service, Some(account))?.map(Arc::new);
                    if let Some(preflight) = &preflight {
                        pressed.note_preflight(&id, &preflight.answer);
                        attempt.antigravity.insert(id, Arc::clone(preflight));
                    }
                    preflight
                }
            }
            None => None,
        };
        let mut order = operations.lock().expect("role operations poisoned");
        let mut basis = |store: &Store, role: &AdapterRole, row: &TerminalRecord| {
            let location = role_location(service, store, &project, &role_cwd(row))?;
            let registered = role.removed_at.is_none();
            let read = Basis::read(self, store, role, row, &location, registered)?;
            first.holds(&read)?;
            Ok::<_, Failure>(read)
        };
        let store_handle = store;
        let initial_mail = if reads_mail {
            let mut db = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*db)? {
                return Ok(result);
            }
            let role = live_role(&db, &args.role_id)?;
            let row = role_terminal(&db, &role)?;
            match read_mail::source(self, service, &db, receipt, args, &role, &row)? {
                Some(input) => Some(input),
                None => {
                    return read_mail::settled(self, service, &mut db, receipt, role, row, false);
                }
            }
        } else {
            None
        };
        let (press, person_named_account, threshold_stop) = {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let threshold_stop = if promotion.is_none() {
                route::threshold_continue(&store, args, &receipt.request.principal)?
            } else {
                None
            };
            let person_named_account = if threshold_stop.is_some() {
                args.expect_account_id.as_deref()
            } else if promotion.is_none() {
                let choice = store.role_choice(&args.role_id).map_err(store_failure)?;
                route::person_named_relaunch(args, &receipt.request.principal, choice.as_ref())
            } else {
                None
            };
            let press = if !reads_mail
                && promotion.is_none()
                && (threshold_stop.is_some()
                    || (!dialogue_resume && route::concerns(&store, args)?))
            {
                // The route asks vendors, so what no account changes is refused before it.
                let (role, row, _, pristine) =
                    relaunchable(service, &store, receipt, args, approval_id)?;
                *seen = Some(basis(&store, &role, &row)?);
                let session = self.session(&row)?;
                super::moves::refuse_moving(&session)?;
                if pristine.is_some() {
                    // A bare resume of a pristine process goes back to its own account.
                    // Keep the caller's arguments so relaunchable can check the evidence again.
                    None
                } else {
                    route::Press::relaunch_with_threshold(
                        service,
                        &store,
                        receipt,
                        args,
                        gates,
                        threshold_stop.clone(),
                    )?
                }
            } else {
                None
            };
            (press, person_named_account, threshold_stop)
        };
        let named = args.account_id.is_some()
            && args.confirm_full_limit.is_none()
            && args.confirm_unknown_limit.is_none();
        let named_client = args.client.is_some();
        let choice = Choice::of(&receipt.request.principal, named, args.by_plan);
        let route = if let Some(press) = press {
            attempt.codex_history = press.codex_history();
            drop(order);
            let route = press.route(service, store, &attempt.excluded, pressed);
            order = operations.lock().expect("role operations poisoned");
            Some(route?)
        } else {
            None
        };
        let original_args = args;
        let routed;
        let args = if let Some(route) = &route {
            route::shown(args.expect_account_id.as_deref(), Some(&route.account_id))?;
            routed = RelaunchArgs {
                client: Some(route.client),
                account_id: Some(route.account_id.clone()),
                ..args.clone()
            };
            &routed
        } else {
            args
        };
        let pick = route.as_ref().and_then(|route| route.pick.clone());
        let mut reset = None;
        // Room alone ended the limit: the line's row then has no reset.
        let mut by_room = false;
        let mut fixed_account = None;
        let mut implicit_claude_home = None;
        let mut moved_to = None;
        let mut restore_limit = None;
        let mut dialogue_source = None;
        let (mut role, row, location, resume, project_record, pristine) = {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let (role, row, binding, pristine) =
                relaunchable(service, &store, receipt, args, approval_id)?;
            if dialogue_resume {
                verified_binding(&role)?;
            }
            if promotion.is_some() {
                promotion::check_target(&store, &role, &row, self.session(&row)?.as_ref())?;
            }
            let read = basis(&store, &role, &row)?;
            if let Some(before) = seen.take() {
                before.stands(&read)?;
            }
            if threshold_stop.is_some()
                && route::threshold_continue(&store, original_args, &receipt.request.principal)?
                    != threshold_stop
            {
                return Err(super::managed_plan::changed());
            }
            *seen = Some(read);
            let resume = if role.local.is_some() {
                binding
            } else if let Some(binding) = &binding {
                let source = resume_source(&store, &row, binding)?;
                resume_registration(service, &store, source.as_deref(), binding.client)?;
                if binding.client == AccountClient::OpenCode2 && source.is_none() {
                    return Err(not_resumable("missing_account"));
                }
                let codex_account = if dialogue_resume {
                    route::shown(args.expect_account_id.as_deref(), source.as_deref())?;
                    route::shown(args.account_id.as_deref(), source.as_deref())?;
                    dialogue_source = Some(dialogue_mode::Source::read(&store, &row, binding)?);
                    fixed_account = source;
                    None
                } else if let Some(source) = source {
                    // A reset answers the existing wait and sends its message on that account.
                    if reads_mail
                        || pristine.is_some()
                        || (args.go_on.is_some() && binding.client == AccountClient::ClaudeCode)
                    {
                        fixed_account = Some(source.clone());
                    }
                    // The accounts of Codex share one history: the plain relaunch below resumes
                    // there, and only the other clients carry it.
                    let shares = route.is_some() && binding.client == AccountClient::Codex;
                    let (target, _) = crate::accounts::select(
                        &store,
                        &ResolveArgs {
                            account_id: args.account_id.clone().or_else(|| fixed_account.clone()),
                            client: args.client.unwrap_or(role.client),
                            role_id: Some(role.id.clone()),
                            project_id: Some(role.project_id.clone()),
                        },
                    )?;
                    if binding.client == AccountClient::ClaudeCode && args.account_id.is_none() {
                        // The default may change again while plan_launch resolves the account.
                        route::shown(args.expect_account_id.as_deref(), Some(&target))?;
                        implicit_claude_home = Some(target.clone());
                    }
                    if target != source && (args.account_id.is_none() || shares) {
                        if let Some(pointer) = gates.confirmation_pointer() {
                            return Err(invalid(pointer));
                        }
                        if binding.client == AccountClient::OpenCode2 {
                            return Err(not_resumable("account_mismatch"));
                        }
                        let account = store
                            .account(&target)
                            .map_err(store_failure)?
                            .ok_or_else(|| not_found("account", &target))?;
                        if let Some(refusal) = crate::accounts::moves::metered_refusal(&account) {
                            return Err(refusal);
                        }
                        if binding.client == AccountClient::ClaudeCode {
                            // Preserve the refusal for a full implicit destination before a move
                            // can ask it again or offer to spend money there.
                            let strict = gates.without_full_confirmation();
                            window_close::check_pressed_resume_limit(
                                service, &store, &row, strict,
                            )?;
                            if let Some(refusal) = crate::accounts::gate::asked_refusal(
                                service,
                                &store,
                                &account,
                                Some(&role.project_id),
                                now(),
                                strict,
                            )
                            .map_err(store_failure)?
                            {
                                return Err(refusal);
                            }
                        }
                        moved_to = Some(target.clone());
                    }
                    // A Claude default can change while the conversation stays in its old home.
                    // Use the copy checks even when the person did not name the destination.
                    let carry =
                        args.account_id.is_some() || binding.client == AccountClient::ClaudeCode;
                    if target != source && !shares && carry {
                        if let Some(pointer) = gates.confirmation_pointer() {
                            return Err(invalid(pointer));
                        }
                        if args.managed.is_some() {
                            return Err(invalid("/args/managed"));
                        }
                        let stop = store.person_stop(&role.id).map_err(store_failure)?;
                        drop(store);
                        let person_stop_release = person_stop::release_for_stop(
                            service,
                            &role,
                            receipt,
                            approval_id,
                            stop,
                        )?;
                        let from = super::moves::RelaunchSource {
                            binding: binding.clone(),
                            role,
                            row,
                            account: source,
                            person_stop_release,
                        };
                        return self.relaunch_move(
                            (service, store_handle),
                            (receipt, args, approval_id),
                            from,
                            super::moves::RelaunchTarget {
                                account: &target,
                                pick,
                                choice,
                                saves: named,
                            },
                            order,
                        );
                    }
                    Some(target)
                } else {
                    None
                };
                if binding.client == AccountClient::Codex {
                    let location = role_location(service, &store, &project, &role_cwd(&row))?;
                    attempt.codex_history = CodexHistory::for_resume(
                        service,
                        &store,
                        &row,
                        binding,
                        codex_account,
                        location.cwd.as_path(),
                    )?;
                }
                if let Some(wait) = &args.go_on {
                    let target = (row.id.as_str(), row.generation);
                    reset = Some(self.check_go_on(service, &store, target, (wait, gates), None)?);
                    by_room = self.by_room(&row.id, row.generation);
                }
                // The route has weighed it for the session's own account.
                if route.is_none() || args.go_on.is_some() {
                    let gates = if moved_to.is_some() {
                        gates.without_full_confirmation()
                    } else {
                        gates
                    };
                    restore_limit =
                        window_close::check_pressed_resume_limit(service, &store, &row, gates)?;
                }
                Some(binding.clone())
            } else {
                None
            };
            let location = role_location(service, &store, &project, &role_cwd(&row))?;
            let project_record = role_project_record(&store, &project)?;
            (role, row, location, resume, project_record, pristine)
        };
        drop(order);
        let client = args
            .client
            .or_else(|| resume.as_ref().map(|binding| binding.client))
            .unwrap_or(role.client);
        let switched = role.client != client;
        if switched {
            role.model = None;
            role.effort = None;
        }
        role.client = client;
        // A replacement shows the client the agent runs on, so only another one is a choice.
        let chose = named_client && switched && {
            let store = store.lock().expect("store poisoned");
            super::managed_plan::read(&store, &project)?.is_some()
        };
        let client_choice = Choice::of(&receipt.request.principal, chose, false);
        if let Some(model) = &args.model {
            role.model.clone_from(model);
        }
        if let Some(effort) = &args.effort {
            role.effort.clone_from(effort);
        }
        if let Some(pick) = &pick {
            pick.apply(&mut role);
        }
        let mut mode = args.managed;
        if route.is_some() {
            // As on a first start: the route may give a client that the request did not name, which
            // has its own mode. One it named keeps the mode it asked for.
            if switched && !named_client {
                if mode == Some(true) {
                    super::super::managed::check_launch_client(role.client, false)?;
                }
                mode = None;
            }
            if role.client == AccountClient::ClaudeCode
                && prepare.is_none()
                && mode != Some(false)
                && (mode == Some(true)
                    || inherited_managed(&store.lock().expect("store poisoned"), &role)?)
            {
                managed_package::prepare(service)?;
            }
        }
        role.patch_profile(args.profile);
        let session = self.session(&row)?;
        super::moves::refuse_moving(&session)?;
        if dialogue_resume
            && session.running().is_some_and(|process| {
                process.generation == row.generation && process.blocks_dialogue_switch()
            })
        {
            return Err(crate::pty::rest::refused(false));
        }
        // Changing the transport of a live conversation does not restart its work.
        // Keep this decision if the source exits while the replacement is planned.
        let switching_running =
            dialogue_resume && matches!(row.state, State::Starting | State::Running);
        let person_stop_release =
            if args.handover.is_none() && promotion.is_none() && !core && !switching_running {
                person_stop::release_for_request(service, store, &role, receipt, approval_id)?
            } else {
                None
            };
        let (mut task_start, task_key) = if let Some(promotion) = &promotion {
            role.control.as_mut().ok_or_else(internal)?.set = ControlSet::Lead;
            let task = promotion.prepare_task(service, store, &role, &row)?;
            if store
                .lock()
                .expect("store poisoned")
                .person_stop(&role.id)
                .map_err(store_failure)?
                .is_some()
            {
                return Err(person_stop_refusal(&role));
            }
            task
        } else {
            (None, None)
        };
        let line = if reset.is_some() {
            let store = store.lock().expect("store poisoned");
            let line = continuation::launch_line(RecoveryCause::Reset);
            Some(
                if store.has_unread_dispatch(&role.id).map_err(store_failure)? {
                    continuation::with_unread_dispatch(line)
                } else {
                    line
                },
            )
        } else {
            None
        };
        let mut prompt = if promotion.is_some() {
            let lead = crate::agents::introductions::lead_assignment();
            Some(task_start.as_ref().map_or_else(
                || lead.to_owned(),
                |task| format!("{lead}\n\n{}", task.prompt),
            ))
        } else {
            args.prompt.clone().or(line)
        };
        let carries_mail = promotion.is_none() && !core && !switching_running;
        let letter = if person_stop_release.is_some() {
            self.waiting_letter(service, store, (&row, &role), true)?
        } else if carries_mail && !reads_mail && prompt.is_none() && role.local.is_none() {
            self.waiting_letter(service, store, (&row, &role), false)?
        } else {
            None
        };
        if let Some((start, brief)) = letter {
            task_start = Some(start);
            prompt = Some(with_start_message(brief, args.prompt.as_deref()));
        }
        let read_mail = carries_mail && resume.is_some() && prompt.is_none();
        if read_mail && role.local.is_some() {
            let store = store.lock().expect("store poisoned");
            prompt = read_dispatch_mail(&store, &role.id)?;
        }
        let add_promotion_terms = |approval: &mut LaunchApproval| {
            if promotion.is_some() {
                approval
                    .request
                    .for_promotion(&args.role_id, args.expect_generation);
                approval.prompt = Some(promotion::approval_text(task_key.as_deref()));
            }
        };
        // As on a first start: an agent's authority is checked before the chosen server is asked or
        // its key read.
        if role.local.is_some() && !is_person(&receipt.request.principal) {
            let mut approval = LaunchApproval {
                request: ApprovalRequest::for_receipt(&receipt.request, approval_id),
                principal: receipt.request.principal.clone(),
                op: receipt.request.op.clone(),
                sandbox_override: args.sandbox,
                selection: None,
                session: None,
                payer: PayerAsked::ELSEWHERE,
                unnamed: false,
                new_role: false,
                managed: false,
                prompt: prompt.clone(),
                same_maker: None,
                checked: None,
            };
            add_promotion_terms(&mut approval);
            let db = store.lock().expect("store poisoned");
            let mut proposed = row.clone();
            proposed.worktree_id.clone_from(&location.worktree);
            let terms = approval.terms(service, &db, &role, &proposed)?;
            service
                .approvals
                .check(service, &db, &approval.request, terms)?;
        }
        let relaunch_account = args.account_id.as_ref().or(fixed_account.as_ref());
        let antigravity = antigravity.filter(|preflight| {
            pick.is_none()
                && role.client == AccountClient::Antigravity
                && relaunch_account.is_none_or(|id| *id == preflight.account.account.id)
        });
        let mail_account = if reads_mail {
            let id = args.expect_account_id.as_deref().ok_or_else(internal)?;
            pressed.check_confirmed_payer(
                service,
                store,
                (role.client, id),
                location.cwd.as_path(),
                gates,
            )?;
            read_mail::read_before_gates(service, store, id, pressed)?;
            Some(id)
        } else {
            None
        };
        let limit_check = match route.as_ref().filter(|route| route.charge_read) {
            Some(route) => pressed.gate_read(&route.account_id),
            None => mail_account.map_or_else(|| pressed.check(None), |id| pressed.gate_read(id)),
        };
        let limit_check = gate::StartLimitCheck {
            person_named_account,
            threshold_stop: threshold_stop.as_ref(),
            ..antigravity
                .as_ref()
                .map_or(limit_check, |preflight| preflight.launch_read())
        };
        let gates =
            if moved_to.is_some() || route.as_ref().is_some_and(|route| route.pick.is_some()) {
                gates.without_full_confirmation()
            } else {
                gates
            };
        let mut mail_offer = None;
        if let Some(id) = mail_account
            && let Err(cause) =
                service.check_start_gates_with_read(id, Some(&project), gates, limit_check)
        {
            if !gate::has_limit_offer(&cause) {
                return Err(cause);
            }
            // A room offer can only leave this path once the planned executable and payer
            // have been proved. The source and its writer still stand.
            mail_offer = Some(cause);
        }
        let mut mail_prompt = None;
        let mut launch = plan_launch(
            service,
            role,
            row,
            location,
            &project_record,
            LaunchOptions {
                managed: mode,
                account_id: relaunch_account.map(String::as_str),
                registered_role: true,
                prompt: prompt.as_deref(),
                mail: if carries_mail && is_person(&receipt.request.principal) {
                    LaunchMail::FirstPrompt
                } else if switching_running {
                    LaunchMail::None
                } else {
                    LaunchMail::WithPrompt
                },
                resume: resume.as_ref(),
                gated: true,
                gates_judged: reads_mail,
                start_bound: crate::accounts::gate::start_bound::StartBound::Open,
                limit_check: Some(limit_check),
                // The agent still stands, and the next look tries again.
                gates: if core && args.go_on.is_some() {
                    Gates::StrictHandover
                } else {
                    gates
                },
                codex_rights: None,
            },
            None,
            task_start.as_ref().map(|start| &start.args),
            (read_mail && prompt.is_none()).then_some(&mut mail_prompt),
            dialogue_source.as_ref(),
            Some((pressed, args.expect_account_id.as_deref())),
        )
        .map_err(|cause| window_close::keep_restore_reason(restore_limit, cause))?;
        let prompt = prompt.or(mail_prompt);
        if resume.is_some() {
            launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
        }
        route::shown(
            args.expect_account_id
                .as_deref()
                .or(implicit_claude_home.as_deref()),
            launch.account.as_ref().map(|row| row.account_id.as_str()),
        )?;
        launch.choice = if dialogue_resume {
            Choice::Keep
        } else {
            choice
        };
        launch.client_choice = client_choice;
        if dialogue_resume || fixed_account.is_some() || gates.confirmation_pointer().is_some() {
            launch.saves_account = false;
        }
        if let Some(route) = &route {
            launch.saves_account = false;
            launch.non_metered = route.non_metered;
            launch.unnamed = route.open;
        } else {
            launch.unnamed = relaunch_account.is_none() && resume.is_none();
        }
        if let Some(pick) = pick {
            let account = pick.recheck(service, &store.lock().expect("store poisoned"), None)?;
            attempt.pin(
                service,
                &pick,
                &account,
                &mut launch.plan,
                args.session == AdapterSessionMode::New && args.expect_account_id.is_none(),
            )?;
            launch.account_pick = Some(pick);
        } else if antigravity.is_none()
            && launch.non_metered
            && moved_to.is_none()
            && let Some(route) = route.as_ref().filter(|route| {
                route.client == AccountClient::Antigravity
                    && (route.asked || route.own_antigravity.is_some())
            })
        {
            let id = &route.account_id;
            let account = store
                .lock()
                .expect("store poisoned")
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(|| not_found("account", id))?;
            crate::accounts::billing_route::pin_antigravity_subscription(
                service,
                &account,
                &mut launch.plan,
                route.own_antigravity.as_ref(),
            )
            .map_err(|cause| cause.error(id))?;
        } else if launch.non_metered
            && moved_to.is_none()
            && route.as_ref().is_some_and(|route| route.asked)
            && let Some(binding) = launch
                .account
                .as_ref()
                .filter(|binding| binding.client == AccountClient::Codex)
            && let Some(resume) = &resume
        {
            let account_id = &binding.account_id;
            let id = resume
                .id
                .as_deref()
                .ok_or_else(|| managed_plan::billing_unverified(account_id))?;
            let account = store
                .lock()
                .expect("store poisoned")
                .account(account_id)
                .map_err(store_failure)?;
            let account = account.ok_or_else(|| not_found("account", account_id))?;
            let codex = service.codex_resume_billing(&account, id, true)?;
            if !super::moves::pin_plan_billing_route(
                service,
                &account,
                &mut launch.plan,
                codex,
                true,
            ) {
                return Err(managed_plan::billing_unverified(account_id));
            }
        }
        launch.save_profile = args.profile;
        launch.sandbox_override = args.sandbox;
        launch.task_start = task_start;
        launch.person_stop_release = person_stop_release;
        let asked = route.as_ref().is_some_and(|route| route.asked);
        let payer = match antigravity {
            Some(preflight) => preflight.payer(
                service,
                &mut launch,
                if route::asked_by_an_agent(&receipt.request.principal)
                    && route.as_ref().is_none_or(|route| !route.non_metered)
                {
                    PayerApproval::NamedStart
                } else {
                    PayerApproval::None
                },
            )?,
            None => launch.ask_payer(service, store, &receipt.request.principal, asked)?,
        };
        if moved_to.is_some() && !asked {
            // No session goes to an account that costs money, and its client may just have said so.
            launch.refuse_metered(&store.lock().expect("store poisoned"))?;
        }
        let mut approval = launch.approval_check(
            receipt,
            approval_id,
            relaunch_account.cloned(),
            true,
            prompt,
            payer,
        );
        if promotion.is_some() {
            if launch.account.as_ref().map(|account| &account.account_id)
                != args.account_id.as_ref()
            {
                return Err(not_resumable("account_mismatch"));
            }
            launch.saves_account = false;
        }
        add_promotion_terms(&mut approval);
        if reads_mail {
            let id = args.expect_account_id.as_deref().ok_or_else(internal)?;
            let proof = read_mail::PayerProof::read(service, store, id, &mut launch);
            let mut db = store.lock().expect("store poisoned");
            let role = live_role(&db, &args.role_id)?;
            let row = role_terminal(&db, &role)?;
            if read_mail::source(self, service, &db, receipt, args, &role, &row)?.is_none() {
                return read_mail::settled(self, service, &mut db, receipt, role, row, false);
            }
            let proof = proof?;
            proof
                .check(
                    service,
                    &db,
                    &project,
                    &launch.plan,
                    launch.gates,
                    launch.person_named_account,
                )
                .map_err(|mut cause| {
                    let fresh = mail_offer
                        .as_ref()
                        .and_then(|offer| offer.details.get("confirm_full_limit"))
                        .filter(|offer| offer["fresh"] == true)
                        .and_then(|offer| offer["read_at"].as_str());
                    gate::mark_full_offer_fresh(&mut cause, fresh);
                    cause
                })?;
            launch.mail_payer = Some(proof);
            launch.non_metered = true;
        }
        let receipt = role_receipt(receipt, &launch.row, &launch.role, launch.task.clone());
        let sent = reset.map(|reset| HistoryRow {
            role_id: launch.role.id.clone(),
            project_id: launch.role.project_id.clone(),
            episode_id: None,
            at: now(),
            kind: RecoveryHistoryKind::Continuation,
            source: if core {
                RecoverySource::Core
            } else {
                RecoverySource::Owner
            },
            cause: Some(RecoveryCause::Reset),
            from_generation: Some(args.expect_generation),
            to_generation: Some(launch.row.generation),
            account_id: launch
                .account
                .as_ref()
                .map(|account| account.account_id.clone()),
            reason: Some("sent".into()),
            due_at: (!by_room).then_some(reset),
            op_id: Some(receipt.request.op_id.to_string()),
        });
        launch.sent.clone_from(&sent);
        let check_go_on = |store: &Store, launch: &RoleLaunch| -> Result<()> {
            let Some(wait) = &args.go_on else {
                return Ok(());
            };
            let account = launch
                .account
                .as_ref()
                .ok_or_else(|| not_resumable("missing_account"))?;
            self.check_go_on(
                service,
                store,
                (launch.row.id.as_str(), args.expect_generation),
                (wait, gates),
                Some(&account.account_id),
            )
            .map(|_| ())
        };
        let check_resume = |store: &Store, launch: &RoleLaunch| -> Result<()> {
            let Some(expected) = &resume else {
                return Ok(());
            };
            if let Some(position) = pristine {
                let role = live_role(store, &launch.role.id)?;
                let current = terminal(store, &launch.row.id)?;
                expect_generation(current.generation, Some(args.expect_generation))?;
                let idle = self
                    .pristine_resume(service, store, &current, &role)?
                    .filter(|idle| idle.position == position && idle.binding == *expected)
                    .ok_or_else(|| not_resumable("unverified"))?;
                check_resume_binding(service, store, &role, &idle.binding, &launch.plan)?;
                check_lease(store, &role, &current, expected, true)
            } else {
                check_waiting_resume(service, store, Some((launch, expected)))?;
                if dialogue_resume {
                    let row = terminal(store, &launch.row.id)?;
                    expect_generation(row.generation, Some(args.expect_generation))?;
                    let current = dialogue_mode::Source::read(store, &row, expected)?;
                    current.check(&launch.plan)?;
                }
                Ok(())
            }
        };
        let wait_ms = args.wait_ms.unwrap_or(0);
        let pause_payer = if wait_ms > 0
            && is_person(&receipt.request.principal)
            && let Some(history) = &attempt.codex_history
            && let Some(account) = launch
                .account
                .as_ref()
                .filter(|account| account.client == AccountClient::Codex)
        {
            let mut payer = PausePayer {
                history,
                account: account.account_id.clone(),
                admitted: None,
                stops: session.stops(),
            };
            payer.admitted = payer.read(service, store)?.1;
            Some(payer)
        } else {
            None
        };
        let mut order = Some(operations.lock().expect("role operations poisoned"));
        let before = seen.take();
        {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let role = live_role(&store, &args.role_id)?;
            let row = role_terminal(&store, &role)?;
            relaunch_generation(&store, &role, &row, args)?;
            super::handovers::refuse(&store, &role.id)?;
            if let Some(before) = before {
                before.stands(&basis(&store, &role, &row)?)?;
            }
        }
        super::moves::refuse_moving(&session)?;
        let progress = progress("relaunching");
        {
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            if let Some(payer) = &pause_payer {
                payer.check_stop(&session)?;
            }
            let mut store = store.lock().expect("store poisoned");
            if dialogue_resume
                && session
                    .running()
                    .is_some_and(|process| process.blocks_dialogue_switch())
            {
                return Err(crate::pty::rest::refused(false));
            }
            if reads_mail {
                let role = live_role(&store, &args.role_id)?;
                let row = role_terminal(&store, &role)?;
                if read_mail::source(self, service, &store, &receipt, args, &role, &row)?.is_none()
                {
                    return read_mail::settled(
                        self, service, &mut store, &receipt, role, row, false,
                    );
                }
                if launch.plan.generation.launch_mail.is_empty() {
                    return Err(crate::pty::rest::refused(false));
                }
            }
            check_resume(&store, &launch)?;
            check_go_on(&store, &launch)?;
            launch.check_model(service, &store, &receipt.request.principal)?;
            // The authority and its revision again under the launch fence.
            crate::supervisor::duty::check_relaunch(
                &store,
                &receipt.request.principal,
                &args.role_id,
                args.recovery_revision,
                args.session == AdapterSessionMode::Resume,
            )?;
            let _ = person_stop::check_release(
                &store,
                &launch.role,
                launch.person_stop_release.as_deref(),
            )?;
            let (checked, mode) = launch.approve_replacement(service, &store, &approval)?;
            check_restart_sandbox(service, &store, mode, &launch.row, &launch.plan)?;
            let decision = (launch.account_pick.as_ref())
                .and_then(|pick| pick.admitted(None, launch.row.generation));
            let changes = history::changes(decision.as_ref());
            if let Some(result) = receipt.admit(&mut store, &progress, &changes)? {
                return Ok(result);
            }
            service.approvals.consume(service, &checked);
            approval.checked = Some(checked);
            launch.approval = Some(approval);
            publish_receipt(service, &store, &receipt)?;
        }
        // What the person had typed when the last check began.
        let position = std::cell::Cell::new(None);
        let brought_back = std::cell::Cell::new(false);
        let mail_taken = std::cell::Cell::new(false);
        let result = (|| {
            let stop = if dialogue_resume {
                dialogue_mode::Stop::ModeSwitch {
                    model: launch.plan.generation.binding.model.as_deref(),
                }
            } else if reads_mail || pristine.is_some() {
                dialogue_mode::Stop::Pristine
            } else {
                dialogue_mode::Stop::Ordinary
            };
            let _fence = self.wait_and_fence(
                service,
                store,
                &session,
                (wait_ms, stop),
                (&operations, &mut order, pause_payer.as_ref()),
                |store| {
                    let mail_source = if let Some(input) = initial_mail {
                        let role = live_role(store, &args.role_id)?;
                        let row = role_terminal(store, &role)?;
                        let Some(observed) =
                            read_mail::source(self, service, store, &receipt, args, &role, &row)?
                        else {
                            mail_taken.set(true);
                            return Ok(());
                        };
                        if input != observed {
                            return Err(crate::pty::rest::refused(false));
                        }
                        Some(observed)
                    } else {
                        None
                    };
                    if pause_payer.is_some() {
                        let role = live_role(store, &args.role_id)?;
                        let row = role_terminal(store, &role)?;
                        relaunch_generation(store, &role, &row, args)?;
                        super::handovers::refuse(store, &role.id)?;
                        super::moves::refuse_moving(&session)?;
                        let location = role_location(service, store, &project, &role_cwd(&row))?;
                        if location.cwd != launch.row.cwd_canonical {
                            return Err(error(
                                ErrorCode::Conflict,
                                "The role checkout changed",
                                true,
                                json!({}),
                            ));
                        }
                        let _ = person_stop::check_release(
                            store,
                            &role,
                            launch.person_stop_release.as_deref(),
                        )?;
                    }
                    if promotion.is_some() {
                        let current = live_role(store, &args.role_id)?;
                        let row = role_terminal(store, &current)?;
                        promotion::check_target(store, &current, &row, &session)?;
                        if let Some(start) = &launch.task_start {
                            promotion::recheck_task(store, &launch, start)?;
                        }
                    }
                    if core {
                        let process = session.running();
                        position.set(process.map(|one| one.writer.owner_input().position));
                    }
                    if let Some(account) = &launch.account {
                        if let Some(proof) = &launch.confirmed_payer {
                            proof.recheck(service, store, &account.account_id, launch.gates)?;
                        }
                        gate::check_unknown_press(
                            service,
                            store,
                            &account.account_id,
                            Some(&project),
                            gates,
                            launch.threshold_continue.is_some(),
                        )?;
                    }
                    check_resume(store, &launch)?;
                    check_pause(service, store, &receipt.request.principal, &project)?;
                    launch.check_model(service, store, &receipt.request.principal)?;
                    if let Some(pick) = &launch.account_pick {
                        pick.recheck_admitted(service, store, None)?;
                    }
                    check_go_on(store, &launch)?;
                    if let Some(approval) = &launch.approval {
                        approval.recheck(service, store, &launch.role, &launch.row)?;
                        let mode = approval.sandbox(store, &launch.role)?.mode;
                        launch.preflight_replacement(service, store, mode)?;
                        check_restart_sandbox(service, store, mode, &launch.row, &launch.plan)?;
                    }
                    if switching_running {
                        let _ = person_stop::check_release(store, &launch.role, None)?;
                        let before = store
                            .claude_generation(&launch.row.id, args.expect_generation)
                            .map_err(store_failure)?;
                        brought_back.set(
                            before.is_some_and(|adapter| adapter.brought_back)
                                && session
                                    .running()
                                    .is_none_or(|process| !process.person_wrote()),
                        );
                    }
                    // The question who pays can have brought new limits since the launch was planned.
                    if let Some(proof) = &launch.mail_payer {
                        proof.check(
                            service,
                            store,
                            &project,
                            &launch.plan,
                            launch.gates,
                            launch.person_named_account,
                        )?;
                    } else {
                        launch.check_account_before_stop(
                            service,
                            store,
                            &receipt.request.principal,
                            session.running().is_some(),
                        )?;
                    }
                    if let Some((position, last_write)) = mail_source {
                        let _access = service
                            .lan
                            .fence
                            .pass(&receipt.request.principal)
                            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
                        if !session.running().is_some_and(|process| {
                            process.writer.stop_for_dispatch(position, last_write)
                        }) {
                            return Err(crate::pty::rest::refused(false));
                        }
                    }
                    Ok(())
                },
            )?;
            if mail_taken.get() {
                let mut db = store.lock().expect("store poisoned");
                let role = live_role(&db, &args.role_id)?;
                let row = role_terminal(&db, &role)?;
                return read_mail::settled(self, service, &mut db, &receipt, role, row, true);
            }
            if switching_running {
                launch.plan.generation.brought_back = brought_back.get();
            }
            let replacing = session.replace_running(store);
            launch.replaces_running = replacing.is_some();
            if let Some(position) = pristine.filter(|_| !core)
                && !session
                    .running()
                    .filter(|process| process.generation == args.expect_generation)
                    .is_some_and(|process| process.writer.stop_for_dispatch(position, None))
            {
                return Err(not_resumable("unverified"));
            }
            if let Some(position) = position.get() {
                self.stop_to_restart(service, store, &session, position)?;
            } else {
                self.stop_role_process(service, store, &session, args.grace_ms, None)?;
            }
            if reads_mail {
                let db = store.lock().expect("store poisoned");
                let gone = db
                    .generation(&session.id, args.expect_generation)
                    .map_err(store_failure)?
                    .is_some_and(|old| {
                        old.state == GenerationState::Ended && old.survivors == Survivors::None
                    });
                if !gone {
                    return Err(not_resumable("source_not_settled"));
                }
            }
            #[cfg(test)]
            self.pass_gate(&session.id);
            let turn = repository_turn(service, store, &project)?;
            {
                let store = store.lock().expect("store poisoned");
                live_role(&store, &launch.role.id)?;
                let location = role_location(service, &store, &project, &role_cwd(&launch.row))?;
                if location.cwd != launch.row.cwd_canonical {
                    return Err(error(
                        ErrorCode::Conflict,
                        "The role checkout changed",
                        true,
                        json!({}),
                    ));
                }
            }
            self.launch_role(
                service,
                store,
                Some(&receipt),
                &session,
                (launch, turn),
                true,
            )
        })();
        if result.is_ok()
            && let Some(sent) = sent
        {
            self.standing.follow(Line {
                terminal: session.id.clone(),
                turn: None,
                record: None,
                until: sent.at.saturating_add(service.recovery.confirm_ms),
                sent,
            });
        }
        finish_role_failure(service, store, &receipt, &progress, result)
    }

    pub(crate) fn stop_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &StopArgs,
        approval_id: Option<&str>,
    ) -> Result<JsonObject> {
        let approval = ApprovalRequest::for_receipt(&receipt.request, approval_id);
        self.end_role(
            service,
            store,
            receipt,
            &args.role_id,
            Some(args),
            None,
            Some((service, &approval)),
        )
    }

    pub(crate) fn remove_role(
        &self,
        service: &Service,
        store: &SharedStore,
        receipt: &Receipt,
        caller: &crate::ipc::Caller,
        id: &str,
    ) -> Result<JsonObject> {
        let by = crate::tasks::caller_holder(caller);
        self.end_role(service, store, receipt, id, None, by.as_ref(), None)
    }

    pub(crate) fn remove_role_with_approval(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        caller: &crate::ipc::Caller,
        id: &str,
        approval_id: Option<&str>,
    ) -> Result<JsonObject> {
        let by = crate::tasks::caller_holder(caller);
        let approval = ApprovalRequest::for_receipt(&receipt.request, approval_id);
        self.end_role(
            service,
            store,
            receipt,
            id,
            None,
            by.as_ref(),
            Some((service, &approval)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn end_role(
        &self,
        service: &Service,
        store: &SharedStore,
        receipt: &Receipt,
        id: &str,
        stop: Option<&StopArgs>,
        by: Option<&TaskHolder>,
        approval: Option<(&Arc<Service>, &ApprovalRequest)>,
    ) -> Result<JsonObject> {
        let project = role_project(store, id)?;
        let operations = self.project_role_operations(&project);
        let _order = operations.lock().expect("role operations poisoned");
        let _turn = repository_turn(service, store, &project)?;
        {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            crate::ipc::control::grants::check_role_mutation(
                &store,
                &receipt.request.principal,
                &receipt.request.op,
                id,
            )?;
        }
        if stop.is_none()
            && let Some(result) =
                remove_waiting_role(self, service, store, receipt, id, by, approval)?
        {
            return Ok(result);
        }
        let session = {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            self.session(&role_terminal(&store, &live_role(&store, id)?)?)?
        };
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let progress = progress(if stop.is_some() {
            "stopping"
        } else {
            "closing"
        });
        let stopped_by_person;
        let receipt = {
            let mut store = store.lock().expect("store poisoned");
            let role = live_role(&store, id)?;
            let row = role_terminal(&store, &role)?;
            expect_generation(row.generation, stop.map(|args| args.expect_generation))?;
            let task = row
                .worktree_id
                .as_ref()
                .map(|id| store.worktree(id))
                .transpose()
                .map_err(store_failure)?
                .flatten()
                .and_then(|worktree| worktree.task);
            let receipt = role_receipt(receipt, &row, &role, task);
            let person_stop = stop.and_then(|_| {
                crate::store::person_stop::PersonStop::new(
                    &receipt.request.principal,
                    receipt.request.op_id.to_string(),
                    now(),
                )
            });
            let person_stop_changes: Vec<_> = person_stop
                .as_ref()
                .map(|mark| Change::SetPersonStop(&role.id, mark))
                .into_iter()
                .collect();
            let since = store.task_max_event().map_err(store_failure)?;
            if let Some(stop) = stop {
                let owner = matches!(
                    receipt.request.principal.kind,
                    crate::wire::common::PrincipalKind::Owner
                        | crate::wire::common::PrincipalKind::Phone
                );
                if stop.stop_now && !owner {
                    return Err(crate::ipc::control::grants::denied(
                        receipt.request.principal.set,
                        "agent.stop",
                        "outside_scope",
                    ));
                }
                if !stop.stop_now
                    && session.running().is_some()
                    && store
                        .return_stop(&row.id, row.generation)
                        .map_err(store_failure)?
                        .is_some()
                {
                    let terminal = self.load_view(service, &store, row)?;
                    let mut view = role.clone();
                    self.live_role_view(&store, &mut view);
                    let response = object(StopResult {
                        role: view,
                        terminal,
                        outcome: StopOutcome::Pending,
                    });
                    let result = receipt.admit_completed(
                        &mut store,
                        &progress,
                        &person_stop_changes,
                        &Completion::Succeeded(response.clone()),
                    )?;
                    if person_stop.is_some() {
                        session.stops.fetch_add(1, Ordering::AcqRel);
                        crate::tasks::publish(service, &store, since);
                        publish_role(service, &store, Some(&role.project_id), &role.id);
                    }
                    return Ok(result.unwrap_or(response));
                }
            }
            let checked = approval
                .map(|(service, request)| {
                    service
                        .approvals
                        .check(service, &store, request, request.role_terms(&role))
                })
                .transpose()?;
            if let Some(result) = receipt.admit(&mut store, &progress, &person_stop_changes)? {
                return Ok(result);
            }
            if person_stop.is_some() {
                crate::tasks::publish(service, &store, since);
                publish_role(service, &store, Some(&role.project_id), &role.id);
                self.publish_stopped_hand_in(service, &store, &role.id);
            }
            // A start that asks its client now does not go on after this.
            session.stops.fetch_add(1, Ordering::AcqRel);
            self.end_press(&role);
            if let Some(checked) = &checked {
                service.approvals.consume(service, checked);
            }
            // An agent that is down already has nothing new to tell, unless somebody was still going
            // to go on with it: this stop ends that wait.
            stopped_by_person = stop.is_some()
                && is_person(&receipt.request.principal)
                && (session.running().is_some()
                    || session.moving().is_some()
                    || store
                        .unfinished_handover(&role.id)
                        .map_err(store_failure)?
                        .is_some()
                    || waits_to_go_on(service, &store, &row.id, &role.id)?);
            if stopped_by_person {
                store
                    .mark_stopped_by_person(&row.id, row.generation)
                    .map_err(store_failure)?;
            }
            // A close wins over a move: it ends at its next step (accounts.md 5.4).
            session.cancel_move();
            super::handovers::interrupt(service, &mut store, &role)?;
            // recovery.md: an explicit stop or removal cancels pending recovery.
            if crate::supervisor::duty::cancel_on_stop(
                service,
                &mut store,
                &role.id,
                if stop.is_some() {
                    crate::supervisor::recovery_reason::RecoveryEndReason::Stopped
                } else {
                    crate::supervisor::recovery_reason::RecoveryEndReason::Removed
                },
            )
            .map_err(store_failure)?
            {
                service.recovery.ended();
            }
            publish_receipt(service, &store, &receipt)?;
            receipt
        };
        let result = (|| {
            // Test build only: the removal is admitted and nothing has stopped (projects.md 7.4).
            crate::projects::create::fault::point("remove_admitted");
            if let Some(result) = self.stop_role_process(
                service,
                store,
                &session,
                stop.and_then(|args| args.grace_ms),
                stop.map(|_| (&receipt, &progress)),
            )? {
                return Ok(result);
            }
            let mut store = store.lock().expect("store poisoned");
            let role = live_role(&store, id)?;
            let row = role_terminal(&store, &role)?;
            if stop.is_some() {
                let terminal = self.load_view(service, &store, row)?;
                let mut role = role;
                self.live_role_view(&store, &mut role);
                if let Some(agent) = &terminal.agent {
                    role.session = Some(agent.session.clone());
                }
                let result = object(StopResult {
                    role,
                    terminal,
                    outcome: StopOutcome::AlreadyExited,
                });
                settle(
                    &mut store,
                    &receipt,
                    &progress,
                    &Completion::Succeeded(result.clone()),
                    &[],
                )?;
                publish_receipt(service, &store, &receipt)?;
                return Ok(result);
            }
            let result = object(json!({"role_id": id}));
            self.finish_role_removal(
                service,
                &mut store,
                &role,
                Some((&session, row)),
                (
                    by,
                    approval.is_some() && is_person(&receipt.request.principal),
                ),
                Some((&receipt, &progress, &result)),
            )?;
            Ok(result)
        })();
        if stopped_by_person {
            self.stays_down(service, store, &session.id);
        }
        finish_role_failure(service, store, &receipt, &progress, result)
    }

    /// `by_person`: a person removed this one role. The end of a whole creation says nothing of them.
    pub(super) fn finish_role_removal(
        &self,
        service: &Service,
        store: &mut Store,
        role: &AdapterRole,
        mut tab: Option<(&Session, TerminalRecord)>,
        (by, by_person): (Option<&TaskHolder>, bool),
        receipt: Option<(&Receipt, &OperationProgress, &JsonObject)>,
    ) -> Result<()> {
        let id = role.id.as_str();
        let at = now();
        let since = store.task_max_event().map_err(store_failure)?;
        let mut changes = Vec::new();
        if by_person {
            changes.push(Change::PersonEndsWork { role: id, at });
        }
        if let Some((_, row)) = &mut tab {
            row.state = State::Closed;
            row.closed_at = Some(at);
            row.updated_at = at;
            crate::tasks::status::terminal_removed(service, store, &row.id);
            changes.extend([
                Change::PutTerminal(row),
                Change::RemoveRole { role: id, by, at },
            ]);
        } else {
            changes.push(Change::RemoveWaitingRole { role: id, by, at });
        }
        let creation = store
            .creation_offering_retry(&role.project_id, (id, true), at)
            .map_err(store_failure)?;
        changes.extend(creation.as_ref().map(Change::PutCreation));
        if let Some((receipt, progress, result)) = receipt {
            settle(
                store,
                receipt,
                progress,
                &Completion::Succeeded(result.clone()),
                &changes,
            )?;
        } else {
            store.apply(&changes).map_err(store_failure)?;
        }
        if let Some(record) = &creation {
            crate::projects::create::publish_updated(service, record);
        }
        let publish_role = || {
            service.hub.publish(
                SubscriptionData::RoleRemoved {
                    role_id: id.into(),
                    project_id: role.project_id.clone(),
                },
                Some(role.project_id.clone()),
            );
        };
        let publish_operation = |store: &Store| match receipt {
            Some((receipt, _, _)) => publish_receipt(service, store, receipt),
            None => Ok(()),
        };
        if let Some((session, row)) = tab {
            service.hub.publish(
                SubscriptionData::TerminalRemoved {
                    terminal_id: row.id.clone(),
                },
                row.project_id.clone(),
            );
            publish_role();
            publish_project(service, store, row.project_id.as_deref());
            publish_operation(store)?;
            session
                .lock_streams()
                .end(&service.hub, StreamEndReason::Closed, session.ring.head());
            crate::tasks::publish(service, store, since);
            crate::handover::remove_role_packs(store, id);
            self.sessions
                .lock()
                .expect("PTY manager poisoned")
                .remove(&row.id);
        } else {
            crate::tasks::publish(service, store, since);
            publish_role();
            publish_operation(store)?;
        }
        Ok(())
    }

    pub(crate) fn project_role_operations(&self, project: &str) -> Arc<Mutex<()>> {
        let mut operations = self
            .role_operations
            .lock()
            .expect("role operations poisoned");
        operations.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = operations.get(project).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        operations.insert(project.into(), Arc::downgrade(&lock));
        lock
    }

    /// The caller holds the project role lock through the registry removal.
    pub(crate) fn stop_sandbox_roles(
        &self,
        service: &Service,
        store: &SharedStore,
        project: &str,
    ) -> Result<()> {
        let rows = {
            let store = store.lock().expect("store poisoned");
            if role_project_record(&store, project)?.origin != ProjectOrigin::Sandbox {
                return Err(invalid("/args/project_id"));
            }
            store
                .roles(Some(project), false)
                .map_err(store_failure)?
                .iter()
                .map(|role| role_terminal(&store, role))
                .collect::<Result<Vec<_>>>()?
        };
        for row in rows {
            let session = self.session(&row)?;
            let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            self.stop_role_process(service, store, &session, None, None)?;
        }
        Ok(())
    }

    /// `receipt: None` is a launch inside a move, which has no request of its
    /// own: its admission is the move's.
    pub(super) fn launch_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: Option<&Receipt>,
        session: &Arc<Session>,
        (launch, turn): (RoleLaunch, crate::git::RepositoryTurn<'_>),
        admitted: bool,
    ) -> Result<JsonObject> {
        self.check_stopping()?;
        let account_check = launch.account_check(receipt.map(|receipt| &receipt.request.principal));
        let RoleLaunch {
            mut role,
            row,
            mut plan,
            trust_project,
            account,
            owned_key,
            task,
            task_cause,
            task_start,
            admitted_prompt,
            refusal_id,
            approval,
            person_stop_release,
            sandbox,
            sandbox_override,
            save_profile,
            new_profile,
            saves_account,
            choice,
            client_choice,
            by_person,
            replaces_running,
            gated,
            rollback,
            // `account_check` has them.
            gates: _,
            start_bound: _,
            person_named_account: _,
            threshold_continue: _,
            codex_stop: _,
            non_metered: _,
            mail_payer,
            confirmed_payer,
            mail_resume,
            named_antigravity_pin: _,
            // Only the question before the start needs it.
            unnamed: _,
            mut handover,
            move_preferences,
            recovery,
            plan_copy,
            account_pick,
            adopting,
            past,
            sent,
            told,
            added_rules,
            held_dispatch_for_reset,
        } = launch;
        pty_size(row.size)?;
        let task = task_start
            .as_ref()
            .map(|start| start.args.task_id.clone())
            .or(task);
        let receipt = receipt.map(|receipt| role_receipt(receipt, &row, &role, task));
        let generation = spawning(service, &row, receipt.as_ref());
        let by_person = by_person
            || receipt
                .as_ref()
                .is_some_and(|receipt| is_person(&receipt.request.principal));
        // A move's rollback and a relaunch that stopped its agent go on with work that was running.
        let unless_paused =
            (!by_person && !rollback && !replaces_running).then(|| role.project_id.clone());
        let mut progress = progress("spawning");
        let prepared;
        let assignment_id;
        let held_payment;
        let clears_person_stop;
        let unread_dispatch_after_reset;
        let save_sandbox;
        let mode;
        let unless_banned;
        let mut threshold_permission = None;
        // A relaunch, a move and a handover have kept their choice where they were admitted.
        let admits = !admitted && handover.is_none();
        if let Some(account) = &account {
            service
                .refresh_account_key(store, &account.account_id)
                .map_err(store_failure)?;
        }
        // The copy of a long conversation takes its time, and nobody waits for the store meanwhile.
        // What went wrong with it is told in its turn, after the checks.
        let staged = (past.as_ref())
            .filter(|selection| selection.carries_file())
            .map(|selection| selection.stage_history(&plan.generation.home));
        #[cfg(test)]
        if let Some(selection) = &past {
            selection.pass_copied(service);
        }
        {
            let mut store = store.lock().expect("store poisoned");
            if service.window_close_pending() {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            if !admitted
                && let Some(receipt) = &receipt
                && let Some(result) = receipt.check(&*store)?
            {
                return Ok(result);
            }
            if let Some(project) = &unless_paused {
                refuse_paused(service, &store, project)?;
            }
            if let Some(source) = &mail_resume {
                source.check_admission(service, &store, session, &role)?;
            }
            let session_mode = plan.generation.binding.session_mode;
            let launching = Launching::read(
                &store,
                &role,
                &row.id,
                account.as_ref().map(|account| account.account_id.as_str()),
                session_mode,
            )?;
            // The picker asks the owner's rules about models by itself.
            // They name accounts' models, so a role on a person's own server is past them.
            unless_banned =
                (unless_paused.is_some() && account_pick.is_none() && role.local.is_none())
                    .then(|| launching.clone());
            if let Some(launching) = &unless_banned {
                launching.check(service, &store)?;
            }
            match &account_pick {
                Some(pick) if admits => drop(pick.recheck(service, &store, None)?),
                Some(pick) => drop(pick.recheck_admitted(service, &store, None)?),
                None => {}
            }
            if let Some(account) = &account {
                if adopting && gated {
                    adoption::check_plan(&store, &role.project_id, &account.account_id)?;
                }
                let Some(record) = store
                    .account(&account.account_id)
                    .map_err(crate::store::dispatch_journal::at!())?
                else {
                    return Err(not_found("account", &account.account_id));
                };
                if !by_person
                    && crate::pty::key_sign_in::unattended_refused(
                        &store,
                        &row.id,
                        row.generation.saturating_sub(1),
                        &record.account.id,
                    )
                    .map_err(store_failure)?
                {
                    return Err(crate::pty::key_sign_in::refusal(
                        &record.account.id,
                        role.client,
                    ));
                }
                service.require_start_key(&record)?;
                service.require_account_home(&record)?;
                if let Some(proof) = &confirmed_payer {
                    proof.recheck_account(service, &store, &record, account_check.gates)?;
                }
                if mail_payer.is_none()
                    && let Some(proof) = &plan.antigravity_pin
                {
                    proof
                        .recheck(service, &record, &plan.spec.program)
                        .map_err(|cause| cause.error(&record.account.id))?;
                }
                let owner_named = account_check.person_named_account && recovery.is_none();
                let confirmed = if let Some(proof) = &mail_payer
                    && mail_resume.is_some()
                {
                    proof.check_unattended(service, &store, &role.project_id, &plan)?
                } else if let Some(proof) = &mail_payer {
                    proof.check(
                        service,
                        &store,
                        &role.project_id,
                        &plan,
                        account_check.gates,
                        owner_named,
                    )?
                } else {
                    account_check.judge(
                        service,
                        &store,
                        &record,
                        (&role.project_id, row.project_id.as_deref()),
                        recovery.as_ref(),
                        replaces_running,
                    )?
                };
                if owner_named {
                    threshold_permission = gate::threshold::permission(
                        &store,
                        &record,
                        Some(&role.project_id),
                        (now(), service.accounts.limits.fresh_ms),
                        confirmed.is_some(),
                    )
                    .map_err(crate::store::dispatch_journal::at!())?;
                    if let (Some(permission), Some((stop, _))) =
                        (&mut threshold_permission, &account_check.threshold_continue)
                    {
                        permission.retain_stop_window(stop, now());
                    }
                }
                if confirmed.is_some() {
                    plan.generation.vendor_quota_confirmed_at = confirmed;
                }
            }
            if let Some(selection) = &past {
                selection.check(service, &store)?;
            }
            if row.generation > 1 {
                let current = terminal(&store, &row.id)?;
                check_respawn(&current, row.generation - 1)?;
                if past.is_none()
                    && let Some(binding) = &plan.generation.previous
                {
                    if adopting {
                        adoption::check_unowned(&store, binding)?;
                    } else if !rollback {
                        check_current_resume(service, &store, &role.id, binding, &plan)?;
                    }
                    check_lease(&store, &role, &current, binding, false)?;
                }
            }
            let preference = approval
                .as_ref()
                .map(|approval| approval.sandbox(&store, &role))
                .transpose()?;
            mode = preference
                .as_ref()
                .map_or(sandbox, |preference| preference.mode);
            sandbox_preflight(service, mode, &store, row.worktree_id.as_deref())?;
            sandbox_launch_preflight(
                service,
                mode,
                &store,
                &plan,
                account.as_ref().map(|binding| binding.account_id.as_str()),
            )?;
            let release =
                person_stop::check_release(&store, &role, person_stop_release.as_deref())?;
            // An account move releases the hold when the target is verified.
            clears_person_stop = if matches!(
                task_cause,
                crate::wire::tasks::TaskEventDataCause::Move
                    | crate::wire::tasks::TaskEventDataCause::Handover
            ) {
                None
            } else {
                release.map(|operation| (role.id.clone(), operation))
            };
            let checked = if let Some(approval) = &approval {
                if admitted {
                    approval.recheck(service, &store, &role, &row)?;
                    None
                } else {
                    let terms = approval.terms(service, &store, &role, &row)?;
                    if plan_copy {
                        LaunchApproval::refuse_asking(&terms)?;
                    }
                    let checked = service.approvals.check(
                        service,
                        &store,
                        &approval.request,
                        terms.clone(),
                    )?;
                    LaunchApproval::require_planned_account(&terms, account.as_ref())?;
                    Some(checked)
                }
            } else {
                None
            };
            if let Some(binding) = account.as_ref().filter(|binding| {
                binding.client == AccountClient::Antigravity
                    && plan.antigravity_pin.is_none()
                    && !rollback
                    && (!by_person || task_start.as_ref().is_some_and(TaskStart::by_the_queue))
            }) {
                let approved_payer = checked
                    .as_ref()
                    .or_else(|| approval.as_ref()?.checked.as_ref())
                    .is_some_and(Checked::approved_payer);
                if !approved_payer {
                    return Err(
                        crate::accounts::billing_route::AntigravityRefusal::SubscriptionUnverified
                            .error(&binding.account_id),
                    );
                }
            }
            // Recheck the episode, policy, authority and room where the spawn is
            // committed; any other start supersedes a pending episode.
            let recovery = match &recovery {
                Some(admission) => Some(admission.admit(service, &store, &row)?),
                None => crate::supervisor::duty::supersede(&store, &role.id, now())
                    .map_err(crate::store::dispatch_journal::at!())?
                    .map(|(episode, row)| (episode, vec![row])),
            };
            if let Some(staged) = staged {
                past::place(staged?)?;
            }
            save_sandbox = sandbox_override.and(preference);
            plan.recorded["sandbox"] = json!(mode);
            // The newest generation still is the one that this launch follows.
            let chosen_client = match client_choice {
                Choice::Keep => store
                    .chosen_client(&row.id)
                    .map_err(crate::store::dispatch_journal::at!())?,
                Choice::Person => Some(role.client),
                Choice::Plan => None,
            };
            if let Some(client) = chosen_client {
                plan.recorded["chosen_client"] = json!(client);
            }
            if let Some(pick) = &account_pick {
                plan.recorded["decision_id"] = json!(pick.decision_id());
            }
            // A window that opens again starts its agents without a request, as they were.
            let chosen = by_person
                && match session_mode {
                    AdapterSessionMode::Resume => !launching.goes_on(),
                    AdapterSessionMode::New => receipt.is_some() || handover.is_some(),
                };
            if let Some(allowed) = launching.keeps(service, &store, chosen) {
                plan.recorded["allowed"] = json!(allowed);
            }
            let allowed_by_person = by_person
                || (checked.as_ref())
                    .or_else(|| approval.as_ref()?.checked.as_ref())
                    .is_some_and(Checked::approved);
            if !allowed_by_person && row.generation > 1 {
                let before = store
                    .claude_generation(&row.id, row.generation - 1)
                    .map_err(crate::store::dispatch_journal::at!())?;
                plan.generation.brought_back |= before.is_some_and(|before| before.brought_back);
            }
            prepared = store
                .prepare_claude_launch(&row.id, &plan)
                .map_err(crate::store::dispatch_journal::at!())?;
            unread_dispatch_after_reset =
                if let Some(limit) = prepared.carried_limit().filter(|_| held_dispatch_for_reset) {
                    let by_itself = matches!(
                        role.client,
                        AccountClient::ClaudeCode | AccountClient::Codex
                    ) && !limit.by_person
                        && !paused(service, &store, &role.project_id)?
                        && store
                            .recovery_policy(&role.id)
                            .map_err(crate::store::dispatch_journal::at!())?
                            .is_some_and(|policy| policy.writes_after(RecoveryCause::Reset))
                        && account
                            .as_ref()
                            .map(|binding| store.account(&binding.account_id))
                            .transpose()
                            .map_err(crate::store::dispatch_journal::at!())?
                            .flatten()
                            .is_some_and(|record| {
                                let session = prepared.session();
                                let cwd = row.cwd_canonical.as_path();
                                (limit.resets_at.is_some() || record.reads_undated_limits())
                                    && crate::accounts::moves::metered_refusal(&record).is_none()
                                    && super::moves::paid_elsewhere(service, &record, session, cwd)
                                        .is_none()
                            });
                    Some(UnreadDispatchAfterReset {
                        by_itself,
                        at: limit.resets_at.map(timestamp),
                    })
                } else {
                    None
                };
            role.worktree_id.clone_from(&row.worktree_id);
            if let Some(id) = &role.worktree_id
                && store
                    .worktree(id)
                    .map_err(crate::store::dispatch_journal::at!())?
                    .is_some_and(|worktree| worktree.location == worktrees::Location::Main)
            {
                role.worktree_id = None;
            }
            // A creation that failed at this role's refused start offers Retry once it runs.
            let writing = (role.id.as_str(), false);
            let creation = store
                .creation_offering_retry(&role.project_id, writing, row.updated_at)
                .map_err(crate::store::dispatch_journal::at!())?;
            let mut changes = vec![
                Change::PutTerminal(&row),
                Change::PutGeneration(&generation),
            ];
            changes.extend(creation.as_ref().map(Change::PutCreation));
            let saved_role = move_preferences.map(|(model, effort)| AdapterRole {
                refused_starts: Vec::new(),
                model,
                effort,
                ..role.clone()
            });
            if let Some(handover) = &mut handover {
                handover.to_generation = Some(row.generation);
                progress = super::handovers::handover_progress(handover);
                progress.phase = Some("spawning".into());
                changes.push(Change::PutHandover(handover));
            } else {
                changes.extend([
                    Change::PutRole(saved_role.as_ref().unwrap_or(&role), row.updated_at),
                    Change::LinkRole {
                        terminal: &row.id,
                        role: &role.id,
                    },
                    Change::PutClaudeLaunch(&prepared),
                ]);
                if let Some(text) = &added_rules {
                    changes.push(Change::PutTeamRules {
                        role: &role.id,
                        text,
                    });
                }
                if let Some(profile) = new_profile {
                    changes.push(Change::SetRoleProfile(&role.id, profile, row.updated_at));
                }
                if approval
                    .as_ref()
                    .is_some_and(|approval| approval.request.promotes_role())
                {
                    changes.push(Change::PromoteRole(&role.id));
                }
                changes.extend(choice.change(&role.id, account.as_ref(), saves_account));
            }
            if plan.generation.binding.session_mode == AdapterSessionMode::New {
                changes.push(Change::RepeatNotices {
                    role: &role.id,
                    within: service.mail.lease_ms,
                });
            }
            if let Some((episode, history)) = &recovery {
                changes.push(Change::PutRecovery(crate::store::RecoveryWrite {
                    policy: None,
                    episode: Some(episode),
                    history,
                    mail: None,
                }));
            }
            if let Some(sent) = &sent {
                changes.push(Change::PutRecovery(crate::store::RecoveryWrite {
                    policy: None,
                    episode: None,
                    history: std::slice::from_ref(sent),
                    mail: None,
                }));
            }
            let pending_document = told
                .as_ref()
                .filter(|mail| mail.text.starts_with(DOCUMENT_LANGUAGE_MAIL_PREFIX))
                .map(|mail| mail.text.as_str());
            changes.push(Change::ClearPendingDocumentMail {
                role: &role.id,
                keep: pending_document,
            });
            let document_already_waits = pending_document
                .map(|text| store.has_unread_note(&role.id, text))
                .transpose()
                .map_err(crate::store::dispatch_journal::at!())?
                .unwrap_or(false);
            if !document_already_waits {
                changes.extend(told.as_ref().map(Change::PutMail));
            }
            let since = store
                .task_max_event()
                .map_err(crate::store::dispatch_journal::at!())?;
            if let Some(id) = &refusal_id {
                crate::ipc::dispatch::refused_starts::check_admission(
                    &store,
                    id,
                    task_start.as_ref().map(|task| task.args.task_id.as_str()),
                )?;
            }
            let task_change = if let Some(start) = &task_start {
                let mut task = crate::tasks::chain::find(
                    &store,
                    &start.caller,
                    "agent.start",
                    &start.args.task_id,
                )?;
                if task.summary.project_id != role.project_id {
                    return Err(crate::tasks::denied(
                        &start.caller,
                        "agent.start",
                        "outside_scope",
                    ));
                }
                crate::tasks::returns::check_subject(&task, start.subject.as_ref())?;
                let queued = start
                    .queued
                    .as_ref()
                    .map(|(id, revision)| {
                        let queued = store
                            .queued_dispatch(id)
                            .map_err(crate::store::dispatch_journal::at!())?
                            .filter(|queued| &queued.approval_revision == revision)
                            .ok_or_else(|| crate::tasks::chain::conflict("changed"))?;
                        let caller = crate::tasks::dispatch_queue::caller(
                            &store,
                            &queued,
                            &role.project_id,
                        )?;
                        if queued.target_generation + 1 != row.generation || caller != start.caller
                        {
                            return Err(crate::tasks::chain::conflict("changed"));
                        }
                        Ok((queued.view, queued.idle_input.is_some()))
                    })
                    .transpose()?;
                let mut planned = task_dispatch_for_start(
                    &store,
                    &start.caller,
                    &start.args,
                    &mut task,
                    &role,
                    &row,
                    start.subject.clone(),
                    start.review_pool.as_ref(),
                    start.review_manifest.as_ref(),
                    start.checks,
                )?;
                if planned.prompt != start.prompt {
                    return Err(crate::tasks::chain::conflict("changed"));
                }
                if let Some((mut queued, idle)) = queued {
                    if queued.attempt != planned.attempt {
                        return Err(crate::tasks::chain::conflict("changed"));
                    }
                    if !idle {
                        crate::tasks::chain::notice(
                            &mut planned.mutation,
                            Some(TaskHolder::Role {
                                role_id: role.id.clone(),
                            }),
                            crate::wire::tasks::TaskNoticeEvent::Dispatched,
                            &planned.id,
                            None,
                            planned.prompt.clone(),
                        );
                    }
                    queued.state = crate::wire::tasks::TaskDispatchQueueState::Admitted;
                    queued.reason = None;
                    queued.error = None;
                    queued.assignment_id = Some(planned.id.clone());
                    crate::tasks::dispatch_queue::update(
                        &mut task,
                        &mut planned.mutation,
                        queued,
                        now(),
                    );
                    planned.mutation.writes.push(
                        crate::store::tasks::TaskWrite::DispatchLaunchReceipt(
                            start.queued.as_ref().ok_or_else(internal)?.0.clone(),
                            receipt
                                .as_ref()
                                .ok_or_else(internal)?
                                .request
                                .op_id
                                .to_string(),
                            !idle && plan.generation.prompt_passed(),
                        ),
                    );
                }
                Some((task, planned))
            } else {
                None
            };
            assignment_id = task_change.as_ref().map(|(_, planned)| planned.id.clone());
            let held = if let Some(receipt) = receipt.as_ref().filter(|receipt| {
                receipt.request.op == "agent.start" && role.client == AccountClient::Codex
            }) {
                store
                    .codex_task_start(&receipt.request.op_id.to_string())
                    .map_err(crate::store::dispatch_journal::at!())?
            } else {
                None
            };
            if let Some(held) = &held {
                person_stop::check_release(&store, &role, held.person_stop_release.as_deref())?;
                codex_task_start::check_payment(service, &store, held)?;
                let caller = codex_task_start::held_caller(service, &store, held)?;
                if held.role_id != role.id
                    || !task_start.as_ref().is_some_and(|start| {
                        // A carried letter keeps its own dispatcher, verified above.
                        start.args.task_id == held.task_id
                            && (start.carried || start.caller == caller)
                    })
                {
                    return Err(codex_task_start::changed());
                }
                changes.push(Change::RemoveCodexTaskStart(&held.op_id));
            }
            held_payment = held
                .as_ref()
                .and_then(|start| codex_task_start::HeldPayment::admitted(&store, start));
            let decision = (account_pick.as_ref())
                .filter(|_| admits)
                .and_then(|pick| pick.admitted(None, row.generation))
                .map(|decision| decision.assigned(assignment_id.as_deref()));
            changes.extend(history::changes(decision.as_ref()));
            let existing =
                crate::tasks::ended::generation_changes(&store, &role, &row, task_cause)?;
            changes.extend(
                existing
                    .iter()
                    .map(|(task, mutation)| Change::MutateTask(task, mutation)),
            );
            if let Some((task, planned)) = &task_change {
                changes.push(Change::MutateTask(task, &planned.mutation));
            }
            let _dispatch_fence = if task_start
                .as_ref()
                .is_some_and(|start| start.queued.is_some())
            {
                let principal = &receipt.as_ref().ok_or_else(internal)?.request.principal;
                if principal.kind == crate::wire::common::PrincipalKind::Phone
                    && !service
                        .lan
                        .devices()
                        .devices
                        .iter()
                        .any(|device| Some(&device.id) == principal.device_id.as_ref())
                {
                    return Err(crate::ipc::Fault::CapabilityRevoked.into_error());
                }
                Some(
                    service
                        .lan
                        .fence
                        .pass(principal)
                        .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?,
                )
            } else {
                None
            };
            if mail_resume.is_some() {
                self.check_stopping()?;
            }
            match &receipt {
                None => store
                    .apply(&changes)
                    .map_err(crate::store::dispatch_journal::at!())?,
                Some(receipt) if admitted => store
                    .update_operation(receipt.request.op_id, &progress, None, now(), &changes)
                    .map_err(crate::store::dispatch_journal::at!())?,
                Some(receipt) => {
                    if let Some(result) = receipt.admit(&mut store, &progress, &changes)? {
                        return Ok(result);
                    }
                }
            }
            if let Some(checked) = &checked {
                service.approvals.consume(service, checked);
            }
            if let Some(record) = &creation {
                crate::projects::create::publish_updated(service, record);
            }
            crate::tasks::publish(service, &store, since);
            let view = self.load_view(service, &store, row.clone())?;
            let mut updated = live_role(&store, &role.id)?;
            self.live_role_view(&store, &mut updated);
            if row.generation == 1 {
                service.hub.publish(
                    SubscriptionData::TerminalAdded { terminal: view },
                    row.project_id.clone(),
                );
            } else {
                service.hub.publish(
                    SubscriptionData::TerminalUpdated { terminal: view },
                    row.project_id.clone(),
                );
            }
            if row.generation == 1 || adopting {
                service.hub.publish(
                    SubscriptionData::RoleAdded { role: updated },
                    row.project_id.clone(),
                );
            } else {
                service.hub.publish(
                    SubscriptionData::RoleUpdated { role: updated },
                    row.project_id.clone(),
                );
            }
            self.wait_changed.notify_waiters();
            if let Some(receipt) = &receipt {
                publish_receipt(service, &store, receipt)?;
            }
        }
        drop(turn);
        // Test build only: the start is admitted and nothing has been spawned (projects.md 7.2).
        crate::projects::create::fault::point("start_admitted");
        let spec = plan.spec.clone();
        // homes.md 1.8 and 1.9: the account's drift check before the launch, and its lock held
        // while the process starts, so no projection or trust write runs across the spawn.
        let account_lock = plan.recorded["account_id"]
            .as_str()
            .map(|account_id| service.before_launch(account_id));
        let _account_held = account_lock.as_ref().map(|lock| {
            lock.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        });
        let is_handover = handover.is_some();
        let by_core = sent.is_some_and(|sent| sent.source == RecoverySource::Core);
        let prompt_from = super::super::managed::prompt_from(
            is_handover || recovery.is_some() || by_core,
            approval
                .as_ref()
                .map(|approval| &approval.principal)
                .or(receipt.as_ref().map(|receipt| &receipt.request.principal)),
        );
        let recovered_on = recovery
            .as_ref()
            .map(|admission| admission.account_id().to_owned());
        let result = self.spawn(
            service,
            store,
            receipt.as_ref(),
            session,
            Spawn {
                row,
                generation,
                spec,
                role: Some(plan),
                threshold_permission,
                owned_key,
                sandbox: mode,
                trust_project,
                sign_in_account: None,
                assignment_id,
                unread_dispatch_after_reset,
                handover: handover.map(|row| super::handovers::SpawnCommit {
                    row,
                    role,
                    prepared,
                    account,
                    saves_account,
                    choice,
                }),
                recovery,
                plan_copy,
                account_pick,
                held_payment,
                unless_paused,
                unless_banned,
                save_sandbox,
                save_profile,
                prompt_from,
                admitted_prompt,
                clears_person_stop,
            },
        );
        if result.is_ok() {
            if let Some(account) = recovered_on {
                service.recovery.took(&account);
            }
            let mut store = store.lock().expect("store poisoned");
            crate::tasks::ended::started_again(service, &mut store, &session.id, by_person);
        }
        match &receipt {
            Some(receipt) if !is_handover => {
                finish_role_failure(service, store, receipt, &progress, result)
            }
            _ => result,
        }
    }

    fn wait_and_fence<'a, 'order>(
        &self,
        service: &Service,
        store: &SharedStore,
        session: &'a Session,
        (wait_ms, stop): (u32, dialogue_mode::Stop<'_>),
        (operations, order, payer): (
            &'order Mutex<()>,
            &mut Option<MutexGuard<'order, ()>>,
            Option<&PausePayer<'_>>,
        ),
        recheck: impl Fn(&Store) -> Result<()>,
    ) -> Result<MutexGuard<'a, ()>> {
        // The pristine path takes the lifecycle lock immediately and rechecks that nobody else
        // has already requested a stop. Its writer position fences the stop below that check.
        let _pending =
            (!matches!(stop, dialogue_mode::Stop::Pristine)).then(|| session.pending_stop());
        let dialogue_resume = matches!(stop, dialogue_mode::Stop::ModeSwitch { .. });
        let deadline = Instant::now() + Duration::from_millis(wait_ms.into());
        let mut read_at_pause: Option<(_, PayerRead)> = None;
        loop {
            self.check_stopping()?;
            if service.status_data().core.state == CoreState::Stopping {
                return Err(crate::ipc::Fault::ShuttingDown.into_error());
            }
            let fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
            if let Some(payer) = payer {
                payer.check_stop(session)?;
            }
            let process = session.running();
            let guard = store.lock().expect("store poisoned");
            let mut refusal = crate::pty::rest::refused(false);
            let paused = if let Some(process) =
                process.as_ref().filter(|_| wait_ms > 0 || dialogue_resume)
            {
                if let dialogue_mode::Stop::ModeSwitch { model } = stop
                    && process.in_dialogue()
                {
                    if process.blocks_dialogue_switch() {
                        return Err(refusal);
                    }
                    let adapter = guard
                        .claude_generation(&session.id, process.generation)
                        .map_err(store_failure)?;
                    if !adapter.is_some_and(|adapter| {
                        adapter.binding.session.verification == AdapterVerification::Verified
                            && matches!(
                                adapter.binding.state,
                                AdapterState::WaitingInput | AdapterState::AtLimit
                            )
                            && (!adapter.ownership_delivery_unconfirmed()
                                || adapter.copy_turn_finished == Some(true))
                    }) {
                        return Err(refusal);
                    }
                    let last_write = process.writer.last_write();
                    if process.writer.line_stands() {
                        return Err(crate::pty::rest::refused(true));
                    }
                    recheck(&guard)?;
                    return if process.stop_for_mode_switch(last_write, model)? {
                        Ok(fence)
                    } else {
                        Err(refusal)
                    };
                }
                if let Some(adapter) = guard
                    .claude_generation(&session.id, process.generation)
                    .map_err(store_failure)?
                {
                    let last_write = process.writer.last_write();
                    refusal = crate::pty::rest::not_idle(&adapter, &process.writer);
                    crate::pty::rest::stands(&adapter, &process.writer, last_write)
                        .then_some(Some((process.generation, last_write)))
                } else {
                    None
                }
            } else {
                Some(None)
            };
            if let Some(stamp) = paused {
                if let Some(payer) = payer {
                    if Instant::now() >= deadline {
                        return Err(refusal);
                    }
                    match read_at_pause.take() {
                        Some((checked, latest)) if checked == stamp => {
                            let (account, latest) = latest?;
                            payer.check(&guard, &account, latest)?;
                        }
                        _ => {
                            // The person can still stop while Codex history is being read.
                            drop(guard);
                            drop(fence);
                            drop(order.take());
                            #[cfg(test)]
                            self.pass_read();
                            let latest = payer.read(service, store);
                            *order = Some(operations.lock().expect("role operations poisoned"));
                            read_at_pause = Some((stamp, latest));
                            continue;
                        }
                    }
                }
                recheck(&guard)?;
                if let Some((_, last_write)) = stamp {
                    let process = process.as_ref().ok_or_else(internal)?;
                    let stopped = match stop {
                        dialogue_mode::Stop::ModeSwitch { model } => {
                            process.stop_for_mode_switch(last_write, model)?
                        }
                        _ => process.writer.stop_if_unchanged(last_write),
                    };
                    if stopped {
                        return Ok(fence);
                    }
                } else {
                    return Ok(fence);
                }
            }
            read_at_pause = None;
            drop(guard);
            drop(fence);
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(refusal);
            }
            std::thread::sleep(remaining.min(MONITOR_INTERVAL));
        }
    }

    /// Ends the running generation only if it is `generation`: a move cleans
    /// up what it started and nothing else (accounts.md 5.4).
    pub(super) fn stop_role_generation(
        &self,
        service: &Service,
        store: &SharedStore,
        session: &Session,
        generation: u64,
        grace_ms: Option<u32>,
    ) -> Result<Option<JsonObject>> {
        let Some(process) = session
            .running()
            .filter(|process| process.generation == generation)
        else {
            return Ok(None);
        };
        let grace = grace_ms.map_or(self.grace, |ms| Duration::from_millis(ms.into()));
        self.finalize(
            service,
            store,
            session,
            process,
            (EndReason::Closed, None, grace),
            None,
        )
    }

    pub(super) fn stop_role_process(
        &self,
        service: &Service,
        store: &SharedStore,
        session: &Session,
        grace_ms: Option<u32>,
        receipt: Option<(&Receipt, &OperationProgress)>,
    ) -> Result<Option<JsonObject>> {
        let Some(process) = session.running() else {
            return Ok(None);
        };
        let grace = grace_ms.map_or(self.grace, |ms| Duration::from_millis(ms.into()));
        self.finalize(
            service,
            store,
            session,
            process,
            (EndReason::Closed, None, grace),
            receipt,
        )
    }
}

pub(super) fn project_cwd(project: &str) -> Cwd {
    Cwd::Project {
        project_id: project.into(),
    }
}

pub(super) fn role_cwd(row: &TerminalRecord) -> Cwd {
    row.worktree_id.as_ref().map_or_else(
        || project_cwd(row.project_id.as_deref().expect("role has a project")),
        |id| Cwd::Worktree {
            worktree_id: id.clone(),
        },
    )
}

pub(super) fn role_location(
    service: &Service,
    store: &Store,
    project: &str,
    cwd: &Cwd,
) -> Result<Location> {
    let location = resolve_location(service, store, cwd)?;
    if location.project.as_deref() != Some(project) {
        return Err(invalid("/args/cwd"));
    }
    Ok(location)
}

pub(super) fn repository_turn<'a>(
    service: &'a Service,
    store: &SharedStore,
    project: &str,
) -> Result<crate::git::RepositoryTurn<'a>> {
    let row = store
        .lock()
        .expect("store poisoned")
        .project(project)
        .map_err(crate::store::dispatch_journal::at!())?
        .filter(|row| row.removed_at.is_none())
        .ok_or_else(|| not_found("project", project))?;
    service
        .repositories
        .enter(&row.common_dir)
        .map_err(crate::ipc::module_error)
}

pub(super) fn live_role(store: &Store, id: &str) -> Result<AdapterRole> {
    store
        .role(id)
        .map_err(crate::store::dispatch_journal::at!())?
        .ok_or_else(|| not_found("role", id))
}

pub(super) fn role_project_record(store: &Store, id: &str) -> Result<ProjectRecord> {
    store
        .project(id)
        .map_err(crate::store::dispatch_journal::at!())?
        .filter(|project| project.removed_at.is_none())
        .ok_or_else(|| not_found("project", id))
}

pub(super) fn role_project(store: &SharedStore, id: &str) -> Result<String> {
    live_role(&store.lock().expect("store poisoned"), id).map(|role| role.project_id)
}

/// Whether the core or a duty was still going to go on with this agent, whose process has ended: by
/// an open recovery, or by the core's own next try.
fn waits_to_go_on(service: &Service, store: &Store, terminal: &str, role: &str) -> Result<bool> {
    let open = store
        .open_episode(role)
        .map_err(crate::store::dispatch_journal::at!())?;
    let waiting = open.is_some_and(|episode| {
        matches!(
            episode.state,
            EpisodeState::Waiting | EpisodeState::Starting
        )
    });
    let after = crate::tasks::ended::after_stop(service, store, terminal, false);
    Ok(waiting
        || after
            .map_err(crate::store::dispatch_journal::at!())?
            .goes_on)
}

pub(super) fn role_terminal(store: &Store, role: &AdapterRole) -> Result<TerminalRecord> {
    let row = terminal(store, role.terminal_id.as_deref().ok_or_else(internal)?)?;
    ensure_open(&row)?;
    Ok(row)
}

fn inherited_managed(store: &Store, role: &AdapterRole) -> Result<bool> {
    let row = role_terminal(store, role)?;
    super::super::managed::inherited_mode(store, &row.id, row.generation)
}

fn new_tab(
    store: &Store,
    role: &AdapterRole,
    location: &Location,
    size: Size,
    at: i64,
) -> Result<TerminalRecord> {
    let position = store
        .terminals(Some(&role.project_id), false)
        .map_err(store_failure)?
        .iter()
        .map(|row| row.position)
        .max()
        .map_or(0, |position| position + 1);
    Ok(TerminalRecord {
        id: Uuid::now_v7().to_string(),
        project_id: Some(role.project_id.clone()),
        worktree_id: location.worktree.clone(),
        cwd: location.cwd.as_str().into(),
        cwd_canonical: location.cwd.clone(),
        shell: Shell {
            program: String::new(),
            args: Vec::new(),
        },
        env_names: Vec::new(),
        title_user: Some(role.title.clone()),
        size,
        state: State::Starting,
        generation: 0,
        position,
        created_at: at,
        updated_at: at,
        closed_at: None,
    })
}

pub(super) fn select_client(
    role: &mut AdapterRole,
    client: AccountClient,
    model: Option<String>,
    effort: Option<String>,
) {
    if role.client != client {
        role.model = None;
        role.effort = None;
    }
    role.client = client;
    role.model = model.or(role.model.take());
    role.effort = effort.or(role.effort.take());
}

/// Where the session files of the agent CLI are: Claude Code's or Codex's account home, or for Qwen Code the
/// runtime directory its environment and settings name (adapters.md 4.4 "Home").
fn resume_home(
    client: AccountClient,
    env: &Environment,
    cwd: &Path,
    owner_home: &Path,
    account_home: Option<&Path>,
) -> PathBuf {
    client
        .definition()
        .resume_home(env, cwd, owner_home, account_home)
}

pub(super) fn plan_role(
    service: &Service,
    role: AdapterRole,
    row: TerminalRecord,
    location: Location,
    project: &ProjectRecord,
    options: LaunchOptions<'_>,
) -> Result<RoleLaunch> {
    plan_start(service, role, row, location, project, options, None, None)
}

/// `starts`: the task that the role is started with.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_start(
    service: &Service,
    role: AdapterRole,
    row: TerminalRecord,
    location: Location,
    project: &ProjectRecord,
    options: LaunchOptions<'_>,
    past: Option<&past::Selection>,
    starts: Option<&crate::wire::tasks::TaskAssignArgs>,
) -> Result<RoleLaunch> {
    plan_launch(
        service, role, row, location, project, options, past, starts, None, None, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn plan_launch(
    service: &Service,
    mut role: AdapterRole,
    mut row: TerminalRecord,
    location: Location,
    project: &ProjectRecord,
    options: LaunchOptions<'_>,
    past: Option<&past::Selection>,
    starts: Option<&crate::wire::tasks::TaskAssignArgs>,
    mail_prompt: Option<&mut Option<String>>,
    dialogue_source: Option<&dialogue_mode::Source>,
    consent: Option<(&super::managed_plan::PressedCharges, Option<&str>)>,
) -> Result<RoleLaunch> {
    let local_proof = crate::accounts::restore_proof::CodexStopRead::default();
    let mut limit_check = options.limit_check.unwrap_or_default();
    let codex_stop = limit_check.codex_stop.unwrap_or(&local_proof);
    limit_check.codex_stop = Some(codex_stop);
    let unregistered =
        (past.is_some() || dialogue_source.is_some()) && options.account_id.is_none();
    if role.local.is_some() {
        local::available()?;
        if role.client != AccountClient::OpenCode2
            || options.account_id.is_some()
            || past.is_some()
            || project.origin == ProjectOrigin::Sandbox
        {
            return Err(local::selection());
        }
    } else {
        crate::accounts::require_launch_available(role.client, "agent.start")?;
    }
    let client = role.client.definition();
    if project.origin == ProjectOrigin::Sandbox && !client.capabilities.sandbox_replay {
        return Err(error(
            ErrorCode::Unsupported,
            "This agent adapter is not implemented",
            false,
            json!({"what": "agent_adapter"}),
        ));
    }
    let managed = super::super::managed::launch_mode(service, &row, role.client, options.managed)?;
    if managed {
        super::super::managed::check_launch_client(
            role.client,
            project.origin == ProjectOrigin::Sandbox,
        )?;
    }
    if let Some(binding) = options.resume.filter(|_| {
        role.local.is_none()
            && options.registered_role
            && past.is_none()
            && project.origin != ProjectOrigin::Sandbox
    }) {
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let source = resume_source(&store, &row, binding)?;
        resume_registration(service, &store, source.as_deref(), binding.client)?;
        if source.is_none() {
            check_plain_resume_session(service, &store, binding)?;
            let home = plain_resume_home(service, &store, &row, binding.client)?;
            check_plain_resume_home(service, &store, binding.client, &home)?;
        }
    }
    row.generation += 1;
    row.state = State::Starting;
    row.updated_at = now();
    row.title_user = Some(role.title.clone());
    row.cwd = location.cwd.as_str().into();
    row.cwd_canonical = location.cwd;
    row.worktree_id = location.worktree;
    let mut env = terminal_environment(service)?;
    #[cfg(feature = "test-loopback")]
    crate::agents::set_test_hook_endpoint(service, &mut env);
    env.set("ADE_PROJECT_ID", &role.project_id);
    if let Some(id) = &row.worktree_id {
        env.set("ADE_WORKTREE_ID", id);
    }
    if managed {
        env.set("DISABLE_UPDATES", "1");
    }
    let cwd = row.cwd_canonical.as_path();
    let mut confirmed_payer = None;
    let (account, scenario) = if let Some(local) = &role.local {
        (local::client(&service.platform, cwd, &env, local)?, None)
    } else if project.origin == ProjectOrigin::Sandbox {
        if options.account_id.is_some() {
            return Err(invalid("/args/account_id"));
        }
        let replay = sandbox::replay_launch(service, project, &role.key, cwd)?;
        role.model = Some("ade-replay".into());
        (
            LaunchAccount {
                account_id: String::new(),
                resolved_by: ResolvedBy::Explicit,
                kind: AccountKind::Subscription,
                program: replay.program,
                home: Some(replay.home),
                client_version: None,
            },
            Some(replay.scenario),
        )
    } else if unregistered {
        (
            LaunchAccount::unregistered(service, role.client, cwd, &env, managed)?,
            None,
        )
    } else {
        let resolve = ResolveArgs {
            client: role.client,
            account_id: options.account_id.map(str::to_owned),
            role_id: options.registered_role.then(|| role.id.clone()),
            project_id: Some(role.project_id.clone()),
        };
        // A start reads a Qwen account's folder again when the stored check is old, as a
        // shell tab's launch does (accounts.md 1.5). A move's rollback goes back as it was.
        if options.gated {
            service.refresh_role_account(&resolve);
        }
        let gates = if options.gated && !options.gates_judged {
            options.gates
        } else {
            Gates::Skipped
        };
        let consent = consent.filter(|_| route::asks_confirmed_payer(role.client, options.gates));
        let account = LaunchAccount::resolve(
            service,
            &resolve,
            cwd,
            &env,
            if consent.is_some() {
                Gates::Skipped
            } else {
                gates
            },
            managed,
            Some(limit_check),
        )?;
        if let Some((pressed, expected)) = consent {
            let id = account.account_id.as_str();
            route::shown(expected, Some(id))?;
            let store = service.store_handle().ok_or_else(internal)?;
            pressed.check_confirmed_payer(
                service,
                &store,
                (role.client, id),
                cwd,
                options.gates,
            )?;
            confirmed_payer = pressed.confirmed_payer();
            if gates != Gates::Skipped {
                service.check_start_gates_with_read(
                    id,
                    Some(&role.project_id),
                    gates,
                    limit_check,
                )?;
            }
        }
        if gates != Gates::Skipped && options.start_bound != StartBound::Open {
            let store = service.store_handle().ok_or_else(internal)?;
            let row = store
                .lock()
                .expect("store poisoned")
                .account(&account.account_id)
                .map_err(crate::store::dispatch_journal::at!())?;
            if let Some(refusal) = row.and_then(|row| {
                gate::start_bound::refusal(service, &row, now(), options.start_bound)
            }) {
                return Err(refusal);
            }
        }
        if role.client == AccountClient::QwenCode {
            service.apply_qwen_runtime(&mut env, &account.account_id)?;
        }
        if role.client == AccountClient::Codex {
            service.apply_codex_store(&mut env, &account.account_id)?;
        }
        (account, None)
    };
    let owner_home = service.platform.paths.home();
    if scenario.is_some()
        && let Some(session) = options
            .resume
            .filter(|_| role.client != AccountClient::OpenCode2)
    {
        let home = resume_home(role.client, &env, cwd, owner_home, account.home.as_deref());
        check_transcript(&home, session)?;
    }
    if let Some(session) = options
        .resume
        .filter(|_| role.client != AccountClient::OpenCode2 && scenario.is_none())
        .filter(|_| !past.is_some_and(past::Selection::carries_file))
    {
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let registration = (!account.account_id.is_empty()).then_some(account.account_id.as_str());
        resume_registration(service, &store, registration, role.client)?;
        if registration.is_none() {
            check_plain_resume_session(service, &store, session)?;
            check_plain_resume_home(
                service,
                &store,
                role.client,
                &owner_home.join(role.client.plain_home()),
            )?;
        }
        let home = resume_home(role.client, &env, cwd, owner_home, account.home.as_deref());
        if registration.is_none() || role.client == AccountClient::QwenCode {
            check_plain_resume_home(service, &store, role.client, &home)?;
        }
        check_transcript(&home, session)?;
    }
    let keeps_wait = crate::agents::open_wait::keeps(&role, managed);
    let mut launch_mail = Vec::new();
    let queued = |store: &Store| {
        let mut ids: Vec<_> = store
            .role_queued_mail(&role.id)
            .map_err(crate::store::dispatch_journal::at!())?
            .into_iter()
            .map(|letter| letter.id)
            .collect();
        ids.sort_unstable();
        Ok::<_, Failure>(ids)
    };
    let mut held_dispatch_for_reset = false;
    let mut released_undated_resume = false;
    let checks_mail_on_resume = mail_prompt.is_some() && options.resume.is_some();
    let mail_prompt = if let (Some(output), Some(binding)) = (mail_prompt, options.resume) {
        let handle = service.store_handle().ok_or_else(internal)?;
        let mut store = handle.lock().expect("store poisoned");
        let previous_limit = |store: &Store| {
            store
                .limit_before_resume(&row.id, row.generation, binding, Some(&account.account_id))
                .map_err(crate::store::dispatch_journal::at!())
        };
        let (mut limit, room) = previous_limit(&store)?;
        released_undated_resume = room;
        if options.gates.pressed()
            && let Some(stopped) = limit.as_ref().filter(|limit| limit.resets_at.is_none())
            && let Some(record) = store
                .account(&account.account_id)
                .map_err(crate::store::dispatch_journal::at!())?
        {
            if record.reads_undated_limits() {
                let since = stopped.since;
                drop(store);
                // The reader coalesces recent questions since the stop. Judge what it saved.
                // A person who has confirmed the start waits for no other answer.
                if options.gates.confirmation_pointer().is_none() {
                    let _ = service.read_limits_after_stop(&account.account_id, since);
                }
                store = handle.lock().expect("store poisoned");
                (limit, released_undated_resume) = previous_limit(&store)?;
            } else {
                released_undated_resume = record.keeps_undated_limit();
            }
        }
        let dispatch = read_dispatch_mail(&store, &role.id)?;
        let has_dispatch = dispatch.is_some();
        if keeps_wait && options.mail == LaunchMail::FirstPrompt {
            launch_mail = queued(&store)?;
        }
        let carries_queued_mail = !launch_mail.is_empty();
        let mail = dispatch.or_else(|| {
            carries_queued_mail
                .then(|| crate::agents::open_wait::read_mail(launch_mail.len() as u64))
        });
        // This launch may bring the letters already queued. The account keeps the stop until
        // the usual evidence ends it, so the next dispatch still goes through its own gates.
        let confirmed_stop =
            matches!(options.gates, Gates::PressedAtUnknown(press) if press.stop.is_some());
        if confirmed_stop {
            *output = mail;
        } else if mail.is_some() {
            if let Some(limit) =
                limit.filter(|limit| limit.resets_at.is_some() || !released_undated_resume)
            {
                // The explicit resume is the person's try after the announced time. Account
                // admission still decides whether this launch can take place.
                let can_continue = match limit.resets_at {
                    Some(reset) if reset <= now() => true,
                    Some(reset) => {
                        if let Some(reading) = store
                            .account(&account.account_id)
                            .map_err(crate::store::dispatch_journal::at!())?
                            .and_then(|account| account.account.limits)
                        {
                            let answer_at = store
                                .limit_evidence_at(&account.account_id, &reading)
                                .map_err(crate::store::dispatch_journal::at!())?
                                .filter(|at| *at >= limit.since);
                            crate::agents::standing::proves_reset(&reading, answer_at, reset)
                        } else {
                            false
                        }
                    }
                    None => false,
                };
                held_dispatch_for_reset = has_dispatch && !can_continue;
                if can_continue {
                    let line = continuation::launch_line(RecoveryCause::Reset);
                    *output = Some(if carries_queued_mail {
                        continuation::with_mail(&line)
                    } else {
                        continuation::with_unread_dispatch(line)
                    });
                }
            } else {
                *output = mail;
            }
        }
        if output.is_none() {
            launch_mail.clear();
        }
        output.as_deref()
    } else {
        None
    };
    let set = role.control.as_ref().map_or_else(
        || ControlSet::for_owner_key(&role.key),
        |control| control.set,
    );
    let owner_assignment = options.mail == LaunchMail::OwnerAssignment
        && !matches!(set, ControlSet::Duty | ControlSet::Agent);
    let added_rules = (owner_assignment && !options.registered_role)
        .then_some(options.prompt)
        .flatten()
        .filter(|text| crate::agents::introductions::is_role_text(text))
        .map(str::to_owned);
    let mut prompt = if owner_assignment {
        options
            .prompt
            .and_then(crate::agents::introductions::first_assignment)
    } else {
        options.prompt
    }
    .or(mail_prompt);
    let mailbox;
    if keeps_wait
        && !checks_mail_on_resume
        && match options.mail {
            LaunchMail::None => false,
            LaunchMail::WithPrompt => prompt.is_some(),
            LaunchMail::FirstPrompt | LaunchMail::OwnerAssignment => true,
        }
    {
        let handle = service.store_handle().ok_or_else(internal)?;
        launch_mail = queued(&handle.lock().expect("store poisoned"))?;
        if !launch_mail.is_empty() {
            mailbox = prompt.map_or_else(
                || crate::agents::open_wait::read_mail(launch_mail.len() as u64),
                continuation::with_mail,
            );
            prompt = Some(&mailbox);
        }
    }
    let kept_wait = prompt
        .filter(|_| keeps_wait)
        .map(continuation::launch_with_wait);
    let prompt = kept_wait.as_deref().or(prompt);
    let forwarder = crate::agents::own_program::forwarder(service)?;
    let mut codex_hook_data = None;
    if scenario.is_none() && role.client == AccountClient::Codex {
        let data = &service.platform.paths.dirs().data;
        if crate::homes::codex_hooks::ensure_forwarder(data, &forwarder).is_ok() {
            codex_hook_data = Some(
                service
                    .platform
                    .paths
                    .canonicalize(data)
                    .map(|path| path.as_path().to_owned())
                    .unwrap_or_else(|_| data.clone()),
            );
        } else {
            service.platform.trace.emit(
                &row.id,
                None,
                ade_platform::Stage::Core("codex.hook_launcher_failed"),
            );
        }
    }
    let home = account
        .home
        .clone()
        .unwrap_or_else(|| owner_home.join(role.client.plain_home()));
    if scenario.is_none() {
        check_permission(role.client, role.permission(), &home, cwd, &env)?;
    }
    let generation_dir = generation_directory(service, &row);
    let request = LaunchRequest {
        terminal_id: &row.id,
        role_id: &role.id,
        generation: row.generation,
        cwd,
        owner_home,
        account: &account,
        resume: options.resume,
        model: dialogue_source
            .and_then(|source| source.model.as_deref())
            .or(role.model.as_deref()),
        effort: dialogue_source
            .and_then(|source| source.effort.as_deref())
            .or(role.effort.as_deref()),
        prompt,
        title: role.shown_title(),
        forwarder: &forwarder,
        generation_dir: &generation_dir,
    };
    let mut plan = match &scenario {
        Some(scenario) => LaunchPlan::build_replay(request, env, row.updated_at, scenario),
        None => client.adapter.launch(request, env, row.updated_at),
    }
    .map_err(|cause| not_launched(role.client, &cause))?;
    if let Some(source) = dialogue_source {
        source.check(&plan)?;
    }
    plan.generation.released_undated_resume = released_undated_resume;
    plan.generation.launch_mail = launch_mail;
    plan.generation.pressed_with_held_dispatch = options.gates.pressed() && held_dispatch_for_reset;
    if options.resume.is_some() && scenario.is_none() && codex_rights::asked_for(&role) {
        let rights = match options.codex_rights {
            Some(rights) => rights.clone(),
            None => codex_rights::read(
                service,
                &codex_rights::Codex {
                    program: &account.program,
                    version: account.client_version.as_deref(),
                    env: &plan.spec.env,
                    home: &home,
                    cwd,
                    trusted: location
                        .checkout_root
                        .then(|| project.canonical_path.as_path()),
                },
            )?,
        };
        plan.resume_with(&rights);
    }
    let mut profile = role.profile.unwrap_or_default();
    let audience = Audience::for_launch(
        set,
        managed,
        profile.answer_language,
        Language::chosen(service),
    );
    profile.answer_language = Some(audience.language);
    apply_profile(
        ade_platform::host_os(),
        &service.platform,
        &mut plan,
        profile,
        owner_home,
    );
    refuse_command_file(&service.platform, &plan, profile)?;
    if scenario.is_none() && role.client == AccountClient::OpenCode2 {
        // The role's own server, while it has one. Nothing of the role is stopped yet.
        let running = service
            .pty
            .get(&row.id)
            .and_then(|session| session.running())
            .and_then(|process| {
                let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
                monitor.as_ref().map(|monitor| monitor.endpoint.clone())
            });
        if let Some(local) = &role.local {
            local::bind(&service.platform, &mut plan, local)?;
        }
        crate::agents::opencode::server::settle(
            &mut plan,
            running.as_ref().filter(|_| role.local.is_none()),
        )
        .map_err(opencode_refused)?;
        if let Some(session) = options.resume.and_then(|binding| binding.id.as_deref()) {
            let store = service.store_handle().ok_or_else(internal)?;
            let store = store.lock().expect("store poisoned");
            plan.generation.model_before = store
                .last_session_model(session)
                .map_err(crate::store::dispatch_journal::at!())?;
        }
    }
    // Recorded with a real Claude Code in the terminal and in the dialogue (control.md 7.4).
    if service.control_availability.available
        && role.control.as_ref().is_some_and(|control| {
            control.idle_compaction
                && crate::claude::compaction::standing(control, role.standing.is_some())
        })
    {
        plan.install_compaction_hooks(&forwarder)
            .map_err(|_| internal())?;
    }
    if managed {
        super::super::managed::prepare_launch(
            service.platform.paths.as_ref(),
            project.canonical_path.as_path(),
            &mut plan,
            location.checkout_root && service.skip_folder_trust(),
            prompt,
        )?;
    }
    let mut owned_key = None;
    if matches!(
        role.client,
        AccountClient::ClaudeCode | AccountClient::Codex
    ) && account.kind == AccountKind::ApiKey
    {
        let store = service.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        let record = store
            .account(&account.account_id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", &account.account_id))?;
        drop(store);
        if record.account.key.is_some() {
            if role.client == AccountClient::ClaudeCode {
                plan.install_account_key_helper(&forwarder)
            } else {
                plan.install_codex_account_key_helper(&forwarder)
            }
            .map_err(|cause| not_launched(role.client, &cause))?;
            plan.generation.uses_owned_key = true;
            owned_key = Some(crate::pty::account_key::Route::checked(
                service,
                role.client,
                &account.account_id,
                &home,
                cwd,
                &plan.spec.env,
            )?);
        }
    }
    if let Some(data) = codex_hook_data {
        plan.install_scoped_codex_hooks(&data, account.client_version.as_deref());
    }
    let documents = service.document_language(&project.id);
    let text = documents.instructions(
        (cwd != project.canonical_path.as_path()).then_some(project.canonical_path.as_path()),
    );
    let instructions = audience.instructions(&text);
    let omitted = if scenario.is_none() {
        let memory = attach_memory(
            service,
            &mut plan,
            &role.project_id,
            &forwarder,
            cwd,
            owner_home,
            &account,
            &row,
        );
        attach_catalogue(
            service,
            &mut plan,
            &role.project_id,
            memory.as_ref(),
            &forwarder,
            cwd,
            owner_home,
            &account,
            &row,
        );
        introduce(
            service,
            &mut plan,
            &role,
            &row,
            starts,
            set,
            &instructions,
            added_rules.as_deref(),
        )?
    } else {
        introduce_on(
            ade_platform::host_os(),
            &service.platform,
            &mut plan,
            &instructions,
            owner_home,
        )?
        .map(|stage| {
            service
                .platform
                .trace
                .emit(&row.id, None, ade_platform::Stage::Core(stage));
            String::new()
        })
    };
    let mut told = None;
    let delivery = if let Some(lines) = omitted {
        let mut fallback = if !lines.is_empty() && matches!(set, ControlSet::Pm | ControlSet::Lead)
        {
            format!("{lines}\n\n{}", audience.reply_instruction())
        } else {
            String::new()
        };
        let hears_mail = crate::agents::open_wait::hears_mail(set);
        let takes_brief = matches!(set, ControlSet::Worker | ControlSet::Reviewer);
        let before_brief = if takes_brief && !lines.is_empty() {
            format!("{lines}\n\n{text}")
        } else {
            text.clone()
        };
        let first_prompt =
            starts.is_some() || ((set == ControlSet::Agent || takes_brief) && prompt.is_some());
        let delivery = if first_prompt
            && plan.introduce_in_task(&service.platform, &before_brief, LATER_ARGS)
        {
            Some(DocumentLanguageDelivery::FirstTask)
        } else if hears_mail && service.control_availability.available && role.control.is_some() {
            if takes_brief {
                fallback = lines;
            }
            fallback = format!("{DOCUMENT_LANGUAGE_MAIL_PREFIX}{text}\n\n{fallback}");
            Some(DocumentLanguageDelivery::Letter)
        } else if hears_mail {
            Some(DocumentLanguageDelivery::Pending)
        } else {
            (documents.project_choice || documents.language != AnswerLanguage::En)
                .then_some(DocumentLanguageDelivery::NotSent)
        };
        if !fallback.is_empty() {
            let fallback = fallback.trim().to_owned();
            let already_unread = delivery != Some(DocumentLanguageDelivery::Letter)
                && shared_role_note(service, &role.id, &fallback)?;
            if !already_unread {
                told = Some(NewMail {
                    id: Uuid::now_v7().to_string(),
                    project_id: role.project_id.clone(),
                    task_id: None,
                    from: TaskActor::Core,
                    owner_source: None,
                    to: TaskMailbox::Role {
                        role_id: role.id.clone(),
                    },
                    kind: TaskMailKind::Note,
                    text: fallback,
                    reply_to: None,
                    sent_at: now(),
                });
            }
        }
        delivery
    } else {
        Some(DocumentLanguageDelivery::Launch)
    };
    if let Some(delivery) = delivery {
        plan.recorded["document_language"] = json!({
            "delivery": delivery,
            "snapshot": (delivery == DocumentLanguageDelivery::Pending).then_some(documents),
        });
    }
    row.shell.program = plan.spec.program.to_string_lossy().into_owned();
    // The original arguments are recorded with the generation, including prompt redaction.
    row.shell.args.clear();
    row.env_names = plan
        .spec
        .env
        .names()
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    if (unregistered || role.local.is_some())
        && let Some(record) = plan.recorded.as_object_mut()
    {
        record.remove("account_id");
        record.remove("resolved_by");
    }
    let codex_stop = codex_stop.proof(&account.account_id);
    let person_named_account =
        limit_check.person_named_account == Some(account.account_id.as_str());
    let account =
        (scenario.is_none() && !unregistered && role.local.is_none()).then_some(AccountBinding {
            account_id: account.account_id,
            client: role.client,
            resolved_by: account.resolved_by,
        });
    Ok(RoleLaunch {
        sandbox: role.sandbox.unwrap_or_default(),
        sandbox_override: None,
        save_profile: None,
        new_profile: None,
        role,
        row,
        plan,
        trust_project: (scenario.is_none() && location.checkout_root)
            .then(|| project.canonical_path.clone()),
        account,
        owned_key,
        task: location.task,
        task_cause: crate::wire::tasks::TaskEventDataCause::Restart,
        task_start: None,
        admitted_prompt: false,
        refusal_id: None,
        approval: None,
        person_stop_release: None,
        saves_account: true,
        choice: Choice::Keep,
        client_choice: Choice::Keep,
        by_person: false,
        replaces_running: false,
        gated: options.gated,
        gates: options.gates,
        start_bound: options.start_bound,
        person_named_account,
        threshold_continue: limit_check
            .threshold_stop
            .cloned()
            .map(|stop| (stop, limit_check.fresh.is_none())),
        codex_stop,
        rollback: false,
        non_metered: false,
        mail_payer: None,
        confirmed_payer,
        mail_resume: None,
        named_antigravity_pin: false,
        unnamed: false,
        handover: None,
        move_preferences: None,
        recovery: None,
        plan_copy: false,
        account_pick: None,
        adopting: false,
        past: None,
        sent: None,
        told,
        added_rules,
        held_dispatch_for_reset,
    })
}

/// Why OpenCode does not start (adapters.md 6.8). A launch without a model that the person chose
/// or set could send their text to one that they did not.
pub(super) fn opencode_refused(cause: Refusal) -> Failure {
    match cause {
        Refusal::NotChosen => error(
            ErrorCode::Unsupported,
            "Choose a model: adehq found none in OpenCode's settings. Without one, OpenCode may \
             send your text to a free model of its own.",
            false,
            json!({"what": "opencode_model_not_chosen", "reason": "opencode_model_not_chosen"}),
        ),
        Refusal::NotListed(model) => error(
            ErrorCode::Unsupported,
            &format!(
                "OpenCode did not find the model {model}. Check OpenCode's sign-in and settings, \
                 or choose another model."
            ),
            false,
            json!({
                "what": "opencode_model_not_found", "reason": "opencode_model_not_found",
                "model": model,
            }),
        ),
        Refusal::NotTaken(model) => error(
            ErrorCode::Unsupported,
            &format!(
                "OpenCode did not confirm the model {model}. The agent was not started and no \
                 text was sent. Try again."
            ),
            false,
            json!({
                "what": "opencode_model_not_confirmed", "reason": "opencode_model_not_confirmed",
                "model": model,
            }),
        ),
        Refusal::Unreadable => error(
            ErrorCode::Unsupported,
            "adehq did not start OpenCode: it could not read its settings in the environment \
             variable OPENCODE_CONFIG_CONTENT. Correct the value or remove the variable, then \
             restart the adehq core.",
            false,
            json!({
                "what": "opencode_content_unreadable", "reason": "opencode_content_unreadable",
            }),
        ),
        Refusal::LocalKey => local::key_error(),
        Refusal::Server => error(
            ErrorCode::SpawnFailed,
            "OpenCode 2 private server could not start",
            false,
            json!({"platform_code": "opencode_server"}),
        ),
    }
}

/// Full access for Codex has quotes in its arguments, which `cmd.exe` cannot pass on, so a Codex
/// command file that is not npm's (pnpm writes one) cannot start with it. Said here, before a
/// relaunch stops the agent, and not by the spawn. A broken npm package has its own words there.
fn refuse_command_file(platform: &Platform, plan: &LaunchPlan, profile: RoleProfile) -> Result<()> {
    use crate::clients::start;

    let client = plan.generation.binding.client;
    if client != AccountClient::Codex
        || profile.permission.is_default()
        || !start::through_cmd(platform, &plan.spec)
        || start::expand(platform, &plan.spec).is_err()
    {
        return Ok(());
    }
    Err(error(
        ErrorCode::Unsupported,
        "Codex cannot start with full access through a command file without its npm package",
        false,
        json!({"what": "permission_profile_launcher", "client": client}),
    ))
}

/// The role's profile at this launch, on every path that starts a client (adapters.md 2.1.2). A
/// launch that cannot take the language goes on without it, and its notes say so. The permission
/// comes first, so the language is measured against the whole Windows command line.
fn apply_profile(
    host: HostOs,
    platform: &Platform,
    plan: &mut LaunchPlan,
    profile: RoleProfile,
    owner_home: &std::path::Path,
) {
    use crate::{clients::start, wire::agents::AdapterNote};

    plan.generation.binding.profile = Some(profile);
    if profile.permission == RolePermission::Full {
        plan.allow_everything();
    }
    let Some(language) = profile.answer_language else {
        return;
    };
    // Only Codex takes it as an argument: one with quotes, which a Windows command file without
    // its npm package refuses, and with the person's own instructions, which can be longer than
    // the line.
    let in_arguments = plan.generation.binding.client == AccountClient::Codex;
    let applied = if in_arguments && start::through_cmd(platform, &plan.spec) {
        false
    } else {
        let before = in_arguments.then(|| (plan.spec.args.clone(), plan.recorded.clone()));
        let applied = plan.answer_in(language, owner_home);
        match before {
            Some((args, recorded))
                if applied
                    && host == HostOs::Windows
                    && !start::fits_windows_line(platform, &plan.spec, LATER_ARGS) =>
            {
                plan.spec.args = args;
                plan.recorded = recorded;
                false
            }
            _ => applied,
        }
    };
    if !applied {
        plan.generation
            .binding
            .notes
            .push(AdapterNote::LanguageNotApplied);
    }
}

/// How agents work (strictness.md 5) goes with every launch, after the stored introduction of a
/// project's one agent (adapters.md 4.6), and names the step in force. A launch that cannot take it
/// starts without it, and the trace says why. Return the working rules for the existing PM and
/// lead mail fallback; the caller chooses how to deliver this launch's document instruction.
#[allow(clippy::too_many_arguments)]
fn introduce(
    service: &Service,
    plan: &mut LaunchPlan,
    role: &AdapterRole,
    row: &TerminalRecord,
    starts: Option<&crate::wire::tasks::TaskAssignArgs>,
    set: ControlSet,
    language_instructions: &str,
    added_rules: Option<&str>,
) -> Result<Option<String>> {
    let trace = |stage| {
        let stage = ade_platform::Stage::Core(stage);
        service.platform.trace.emit(&row.id, None, stage);
    };
    let store = service.store_handle().ok_or_else(internal)?;
    let worktree = row.worktree_id.as_deref();
    let mut lines = strictness::at_launch(service, &store, role, set, worktree, starts)
        .unwrap_or_else(|_| {
            trace("introduction.step_unreadable");
            strictness::text::launch(set)
        });
    let own = {
        let store = store.lock().expect("store poisoned");
        if store
            .was_the_only_agent(&role.id)
            .map_err(crate::store::dispatch_journal::at!())?
        {
            lines = format!("{}\n\n{lines}", strictness::text::HAS_A_TEAM);
        }
        if role.client == AccountClient::ClaudeCode
            && crate::claude::compaction::enabled(role)
            && let Some(control) = &role.control
            && let (Some(corrections), Some(restart)) =
                (&control.corrections_path, &control.restart_path)
        {
            let created = store
                .created_role_memory(&role.project_id, &role.id)
                .map_err(crate::store::dispatch_journal::at!())?;
            if created.contains(corrections)
                && created.contains(restart)
                && let Some(project) = store
                    .project(&role.project_id)
                    .map_err(crate::store::dispatch_journal::at!())?
            {
                let path = |relative: &str| {
                    project
                        .canonical_path
                        .as_path()
                        .join(relative)
                        .display()
                        .to_string()
                };
                lines.push_str(&format!(
                    "\n\nAppend the owner's corrections to {}. Update {} with what is done, in progress, and next before handing off.",
                    path(corrections), path(restart),
                ));
            }
        }
        let saved = if role.first_prompt_set == Some(true) {
            store
                .team_prompt(&role.id)
                .map_err(crate::store::dispatch_journal::at!())?
        } else {
            None
        };
        if store
            .agent_mode(&role.project_id)
            .map_err(crate::store::dispatch_journal::at!())?
            == Some(AdapterAgentMode::Team)
            && let Some(rules) =
                crate::agents::introductions::rules(set, added_rules.or(saved.as_deref()))
        {
            lines.push_str("\n\n");
            lines.push_str(&rules);
        }
        store
            .introduction(&role.id)
            .map_err(crate::store::dispatch_journal::at!())?
    };
    let launch = format!("{lines}\n\n{language_instructions}");
    let text = own.map_or_else(
        || launch.clone(),
        |own| format!("{}\n\n{launch}", crate::agents::introductions::single(&own)),
    );
    let host = ade_platform::host_os();
    let owner_home = service.platform.paths.home();
    let Some(left_out) = introduce_on(host, &service.platform, plan, &text, owner_home)? else {
        return Ok(None);
    };
    trace(left_out);
    Ok(Some(lines))
}

fn shared_role_note(service: &Service, role: &str, text: &str) -> Result<bool> {
    service
        .store_handle()
        .ok_or_else(internal)?
        .lock()
        .expect("store poisoned")
        .has_unread_note(role, text)
        .map_err(crate::store::dispatch_journal::at!())
}

/// Room on a Windows command line for what a Codex launch gets after this step: the billing
/// provider and the trust of its folder, which holds the folder's path.
const LATER_ARGS: usize = 1_024;

/// The stage to trace when the launch goes on without the text.
fn introduce_on(
    host: HostOs,
    platform: &Platform,
    plan: &mut LaunchPlan,
    text: &str,
    owner_home: &std::path::Path,
) -> Result<Option<&'static str>> {
    use crate::{agents::introduction::Introduced, clients::start};

    if start::through_cmd(platform, &plan.spec) {
        return Ok(Some("introduction.command_file"));
    }
    let (args, recorded) = (plan.spec.args.clone(), plan.recorded.clone());
    Ok(
        match plan.introduce(text, owner_home).map_err(|_| internal())? {
            // The person's own long Codex instructions or a long first message share the line.
            Introduced::Passed
                if host == HostOs::Windows
                    && plan.spec.args != args
                    && !start::fits_windows_line(platform, &plan.spec, LATER_ARGS) =>
            {
                plan.spec.args = args;
                plan.recorded = recorded;
                Some("introduction.too_long")
            }
            Introduced::Passed | Introduced::Empty => None,
            Introduced::OwnerConfigUnreadable => Some("introduction.owner_config_unreadable"),
            Introduced::Unsupported => Some("introduction.unsupported"),
        },
    )
}

/// The project's memory (homes.md 4.2, 4.3): when its switch (or the catalogue's default) turns it
/// on and its memory was set up, this launch gets ADE's `ade-memory` entry. A memory problem never
/// stops the role: it is traced and the launch goes on without the entry.
#[allow(clippy::too_many_arguments)]
fn attach_memory(
    service: &Service,
    plan: &mut LaunchPlan,
    project_id: &str,
    forwarder: &Path,
    cwd: &Path,
    owner_home: &Path,
    account: &LaunchAccount,
    row: &TerminalRecord,
) -> Option<ade_memory::entry::MemoryLaunch> {
    use crate::agents::memory::{HomeFacts, MemoryAttach, attach_with_entry};
    let home = HomeFacts {
        cwd,
        owner_home,
        account_home: account.home.as_deref(),
    };
    let (outcome, memory) = match attach_with_entry(
        plan,
        &service.platform.paths.dirs().data,
        project_id,
        forwarder,
        &home,
        &generation_directory(service, row),
    ) {
        Ok(done) => done,
        Err(_) => {
            service.platform.trace.emit(
                &plan.spec.tag,
                None,
                ade_platform::Stage::Core("memory.attach_failed"),
            );
            return None;
        }
    };
    let reason = match outcome {
        MemoryAttach::Attached | MemoryAttach::Off => return memory,
        MemoryAttach::LeftOutOwnerName => "memory.left_out_owner_name",
        MemoryAttach::NoDefaultsFile => "memory.no_defaults_file",
        MemoryAttach::NotYet => "memory.not_yet",
    };
    service
        .platform
        .trace
        .emit(&plan.spec.tag, None, ade_platform::Stage::Core(reason));
    None
}

/// The catalogue MCP servers of the project (homes.md 2.5): the launch set of its switches, passed
/// as the client takes it, and the set's hash recorded with the generation. A problem is traced and
/// the launch goes on without the catalogue servers.
#[allow(clippy::too_many_arguments)]
fn attach_catalogue(
    service: &Service,
    plan: &mut LaunchPlan,
    project_id: &str,
    memory: Option<&ade_memory::entry::MemoryLaunch>,
    forwarder: &Path,
    cwd: &Path,
    owner_home: &Path,
    account: &LaunchAccount,
    row: &TerminalRecord,
) {
    use crate::agents::mcp::{
        HomeFacts, McpAttach, StoreVariables, attach_for_project, catalogue_at_head,
        projected_names,
    };
    let data_dir = &service.platform.paths.dirs().data;
    // A Codex home's key runs `<data>/bin/ade-mcp` whatever the project's set is, so the link
    // exists before any launch.
    let mut reason = crate::ade_mcp::install_launcher(data_dir, forwarder)
        .err()
        .map(|_| "mcp.launcher_failed");
    // A Qwen launch left plain because his defaults hold a literal credential shows the reason.
    if plan.recorded["owner_defaults_credential"] == true {
        reason = reason.or(Some("mcp.owner_defaults_credential"));
    }
    let home = HomeFacts {
        cwd,
        owner_home,
        account_home: account.home.as_deref(),
    };
    // The catalogue of the committed revision at launch, never the working tree.
    let (revision, catalogue) = match catalogue_at_head(
        service.platform.paths.as_ref(),
        &crate::homes::source::RunnerGit(service.git_runner()),
    ) {
        Ok(Some((revision, catalogue))) => (Some(revision), catalogue),
        Ok(None) => (None, Default::default()),
        Err(_) => {
            reason = reason.or(Some("mcp.catalogue_unreadable"));
            (None, Default::default())
        }
    };
    let projected = projected_names(service.platform.paths.clone(), &account.account_id);
    let attached = attach_for_project(
        plan,
        data_dir,
        project_id,
        &catalogue,
        revision.as_deref(),
        memory,
        &home,
        &projected,
        &generation_directory(service, row),
        &StoreVariables(service.platform.secrets.as_ref()),
    );
    reason = reason.or(match attached {
        McpAttach::Attached { missing, .. } if !missing.is_empty() => Some("mcp.variables_missing"),
        McpAttach::NoDefaultsFile => Some("mcp.no_defaults_file"),
        McpAttach::OwnerDefaultsCredential => Some("mcp.owner_defaults_credential"),
        // Antigravity waits for S11-c's recording of the workspace plugin, as memory does.
        McpAttach::Attached { .. } | McpAttach::Nothing | McpAttach::NotYet => None,
    });
    if let Some(reason) = reason {
        service
            .platform
            .trace
            .emit(&plan.spec.tag, None, ade_platform::Stage::Core(reason));
    }
}

/// The payer of the role's exact conversation, only if it lives on the account just resolved.
pub(crate) fn resolved_codex_payer(
    service: &Service,
    args: &ResolveArgs,
    resolved: &AccountBinding,
) -> Option<PaidElsewhere> {
    if resolved.client != AccountClient::Codex {
        return None;
    }
    let (role_id, project_id) = (args.role_id.as_deref()?, args.project_id.as_deref()?);
    CodexHistory::read_payer(
        service,
        resolved_codex_history(service, resolved, role_id, project_id),
    )
}

fn resolved_codex_history(
    service: &Service,
    resolved: &AccountBinding,
    role_id: &str,
    project_id: &str,
) -> Result<Option<(AccountRecord, CodexHistory)>> {
    let shared = service.store_handle().ok_or_else(internal)?;
    let store = shared.lock().map_err(|_| internal())?;
    let Some(role) = store.role(role_id).map_err(store_failure)? else {
        return Ok(None);
    };
    if role.removed_at.is_some()
        || role.project_id != project_id
        || !role.session.as_ref().is_some_and(saved_codex_session)
    {
        return Ok(None);
    }
    let Some(row) = codex_history_terminal(&store, &role)? else {
        return Ok(None);
    };
    let pristine;
    let binding = match verified_binding(&role) {
        Ok(binding) => binding,
        Err(_) => {
            let Some(idle) = service.pty.pristine_resume(service, &store, &row, &role)? else {
                return Ok(None);
            };
            pristine = idle;
            &pristine.binding
        }
    };
    let source = resume_source(&store, &row, binding)?;
    let cwd = role_location(service, &store, project_id, &role_cwd(&row))?;
    let Some(mut history) =
        CodexHistory::for_resume(service, &store, &row, binding, source, cwd.cwd.as_path())?
    else {
        return Ok(None);
    };
    // The last drain can miss a rollout that is present again when a person presses Resume.
    history.check_rollout = !binding.resumable;
    let account_id = &resolved.account_id;
    let account = store
        .account(account_id)
        .map_err(store_failure)?
        .ok_or_else(|| not_found("account", account_id))?;
    Ok(Some((account, history)))
}

fn saved_codex_session(binding: &AdapterSession) -> bool {
    binding.client == AccountClient::Codex && binding.id.is_some()
}

fn codex_history_terminal(store: &Store, role: &AdapterRole) -> Result<Option<TerminalRecord>> {
    let Some(id) = role.terminal_id.as_deref() else {
        return Ok(None);
    };
    let row = terminal(store, id)?;
    Ok((row.state != State::Closed).then_some(row))
}

/// The finished offer can name the exact conversation's payer independently of the account's credits.
fn finish_limit_offer(
    service: &Service,
    store: &SharedStore,
    mut refusal: Failure,
    conversation: Option<CodexHistory>,
) -> Failure {
    let Some(conversation) = conversation else {
        return refusal;
    };
    if refusal.admitted {
        return refusal;
    }
    let Some(offer) = ["confirm_full_limit", unknown_limit::FIELD]
        .into_iter()
        .find(|key| refusal.details.get(*key).is_some_and(Value::is_object))
    else {
        return refusal;
    };
    let Some(id) = refusal.details.get("account_id").and_then(Value::as_str) else {
        return refusal;
    };
    let history = (|| -> Result<_> {
        let store = store.lock().map_err(|_| internal())?;
        let account = store
            .account(id)
            .map_err(store_failure)?
            .ok_or_else(|| not_found("account", id))?;
        Ok((account.account.client == AccountClient::Codex).then_some((account, conversation)))
    })();
    if let Some(payer) = CodexHistory::read_payer(service, history)
        && let Some(offer) = refusal
            .details
            .get_mut(offer)
            .and_then(Value::as_object_mut)
    {
        offer.insert("paid_elsewhere".into(), json!(payer));
    }
    refusal
}

pub(super) fn verified_binding(role: &AdapterRole) -> Result<&AdapterSession> {
    let session = role
        .session
        .as_ref()
        .ok_or_else(|| not_resumable("pending"))?;
    match session.verification {
        AdapterVerification::Pending => Err(not_resumable("pending")),
        AdapterVerification::Unverified => Err(not_resumable("unverified")),
        AdapterVerification::Verified => Ok(session),
    }
}

fn check_transcript(home: &Path, binding: &AdapterSession) -> Result<()> {
    let id = binding
        .id
        .as_deref()
        .ok_or_else(|| not_resumable("pending"))?;
    if !transcript_exists(binding.client, home, id) {
        return Err(not_resumable("missing"));
    }
    Ok(())
}

fn transcript_exists(client: AccountClient, home: &Path, id: &str) -> bool {
    Transcript::find_for(client, home, id).is_ok_and(|transcript| transcript.is_some())
}

fn resume_registration(
    service: &Service,
    store: &Store,
    account: Option<&str>,
    client: AccountClient,
) -> Result<Option<crate::store::AccountRecord>> {
    account
        .map(|id| {
            let row = store
                .account(id)
                .map_err(crate::store::dispatch_journal::at!())?
                .filter(|row| row.account.client == client)
                .ok_or_else(|| not_resumable("missing_account"))?;
            service
                .require_account_home(&row)
                .map_err(|_| not_resumable("missing_account"))?;
            Ok(row)
        })
        .transpose()
}

fn check_plain_resume_home(
    service: &Service,
    store: &Store,
    client: AccountClient,
    home: &Path,
) -> Result<()> {
    let accounts = store
        .history_accounts()
        .map_err(crate::store::dispatch_journal::at!())?;
    if service.plain_history_allowed(&accounts, client, home) {
        Ok(())
    } else {
        Err(not_resumable("missing"))
    }
}

fn plain_resume_home(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
    client: AccountClient,
) -> Result<PathBuf> {
    Ok(store
        .claude_generation(&row.id, row.generation)
        .map_err(crate::store::dispatch_journal::at!())?
        .map_or_else(
            || service.platform.paths.home().join(client.plain_home()),
            |generation| generation.home,
        ))
}

fn check_plain_resume_session(
    service: &Service,
    store: &Store,
    binding: &AdapterSession,
) -> Result<()> {
    if binding.client != AccountClient::OpenCode2
        && let Some(id) = binding.id.as_deref()
        && !service.history_session_allowed(store, binding.client, id)?
    {
        return Err(not_resumable("missing"));
    }
    Ok(())
}

pub(super) fn check_current_resume(
    service: &Service,
    store: &Store,
    role: &str,
    expected: &AdapterSession,
    plan: &LaunchPlan,
) -> Result<()> {
    let role = live_role(store, role)?;
    let binding = verified_binding(&role)?;
    if binding.id != expected.id || binding.client != expected.client {
        return Err(not_resumable("unverified"));
    }
    check_resume_binding(service, store, &role, binding, plan)
}

pub(super) fn check_resume_binding(
    service: &Service,
    store: &Store,
    role: &AdapterRole,
    binding: &AdapterSession,
    plan: &LaunchPlan,
) -> Result<()> {
    let row = role_terminal(store, role)?;
    let account = resume_source(store, &row, binding)?;
    resume_registration(service, store, account.as_deref(), binding.client)?;
    let planned_account = plan.recorded["account_id"]
        .as_str()
        .filter(|id| !id.is_empty());
    if binding.client == AccountClient::OpenCode2 {
        if account.as_deref() != planned_account {
            return Err(not_resumable("account_mismatch"));
        }
        let selected = &plan.recorded["local"];
        if let Some(local) = &role.local {
            if account.is_some()
                || local.id.as_deref() != selected["id"].as_str()
                || Some(local.model.as_str()) != selected["model"].as_str()
            {
                return Err(local::selection());
            }
        } else if !selected.is_null() {
            return Err(local::selection());
        }
        return Ok(());
    }
    resume_registration(service, store, planned_account, binding.client)?;
    if account.is_none() {
        check_plain_resume_session(service, store, binding)?;
    }
    if account.is_none() || binding.client == AccountClient::QwenCode {
        check_plain_resume_home(service, store, binding.client, &plan.generation.home)?;
    }
    check_transcript(&plan.generation.home, binding)
}

fn check_waiting_resume(
    service: &Service,
    store: &Store,
    resume: Option<(&RoleLaunch, &AdapterSession)>,
) -> Result<()> {
    if let Some((launch, expected)) = resume {
        check_current_resume(service, store, &launch.role.id, expected, &launch.plan)?;
        let current = terminal(store, &launch.row.id)?;
        check_lease(store, &launch.role, &current, expected, true)?;
    }
    Ok(())
}

pub(super) fn check_lease(
    store: &Store,
    role: &AdapterRole,
    row: &TerminalRecord,
    binding: &AdapterSession,
    before_stop: bool,
) -> Result<()> {
    let id = binding
        .id
        .as_deref()
        .ok_or_else(|| not_resumable("pending"))?;
    // recovery.md: an outside launcher owns this session; ADE launches none of
    // it, whichever role row names it.
    if store
        .outside_recovery(binding.client, id)
        .map_err(crate::store::dispatch_journal::at!())?
    {
        return Err(not_resumable("outside_authority"));
    }
    if let Some(lease) = store
        .claude_lease(id, &role.id, binding.client)
        .map_err(crate::store::dispatch_journal::at!())?
    {
        if lease.role != role.id && before_stop {
            return Err(error(
                ErrorCode::SessionBusy,
                "Another role holds the session lease",
                true,
                json!({}),
            ));
        }
        let stopped_by_this = before_stop
            && lease.active
            && lease.terminal == row.id
            && lease.generation == row.generation;
        if !stopped_by_this {
            return Err(not_resumable("lease_held"));
        }
    }
    // A plain terminal has no lease, but its client writes the same session file.
    match store
        .session_terminal(binding.client, id, &row.id)
        .map_err(crate::store::dispatch_journal::at!())?
    {
        Some(open) => Err(super::past::session_open(binding.client, &open)),
        None => Ok(()),
    }
}

pub(super) fn not_resumable(reason: &str) -> Failure {
    error(
        ErrorCode::NotResumable,
        "The current session cannot be resumed",
        false,
        json!({"reason": reason}),
    )
}

/// The answer to a launch that the client's adapter did not build.
fn not_launched(client: AccountClient, cause: &std::io::Error) -> Failure {
    let name = client_name(client);
    let resume = |reason: &str, why: String| {
        error(
            ErrorCode::NotResumable,
            &format!("The session was not resumed: {why}"),
            false,
            json!({"reason": reason, "client": client}),
        )
    };
    match Refused::of(cause) {
        Some(Refused::ClientTooOld) => {
            // An older Antigravity can lose the folder of its commands with the launch that began
            // the session, and an update does not bring it back (adapters.md 4.5 "Version").
            let then = match client {
                AccountClient::Antigravity => "start a new session",
                _ => "try again",
            };
            let why =
                format!("the {name} version is too old or unknown. Update {name} and {then}.");
            resume("client_too_old", why)
        }
        Some(Refused::HooksDisabled) => resume(
            "hooks_disabled",
            format!(
                "hooks are switched off in the {name} settings, and without them adehq cannot see \
                 what the agent does. Switch them on and try again."
            ),
        ),
        Some(refused @ Refused::BillingRoute(routes)) => error(
            ErrorCode::Unsupported,
            &refused.to_string(),
            false,
            json!({
                "what": "billing_route", "reason": "billing_route", "client": client,
                "routes": routes, "min_version": antigravity::min_version(),
            }),
        ),
        None => match cause.kind() {
            std::io::ErrorKind::Unsupported => not_resumable("unverified"),
            std::io::ErrorKind::InvalidInput => invalid("/args"),
            _ => internal(),
        },
    }
}

/// `role.remove` of a role that never started has no tab and no process: one store transaction
/// removes it with its account rows and its first prompt (projects.md 7.5). `None` when the role
/// has a tab, which the caller removes as before.
fn remove_waiting_role(
    manager: &Manager,
    service: &Service,
    store: &SharedStore,
    receipt: &Receipt,
    id: &str,
    by: Option<&TaskHolder>,
    approval: Option<(&Arc<Service>, &ApprovalRequest)>,
) -> Result<Option<JsonObject>> {
    let mut store = store.lock().expect("store poisoned");
    if let Some(result) = receipt.check(&*store)? {
        return Ok(Some(result));
    }
    let role = live_role(&store, id)?;
    if role.terminal_id.is_some() {
        return Ok(None);
    }
    let mut request = receipt.request.clone();
    request.target = Some(OperationTarget {
        kind: "role".into(),
        id: role.id.clone(),
    });
    request.scope = OperationScope {
        requester: request.scope.requester.clone(),
        project_id: Some(role.project_id.clone()),
        ..OperationScope::default()
    };
    let receipt = Receipt { request };
    let progress = progress("removing");
    let checked = approval
        .map(|(service, request)| {
            service
                .approvals
                .check(service, &store, request, request.role_terms(&role))
        })
        .transpose()?;
    if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
        return Ok(Some(result));
    }
    if let Some(checked) = &checked {
        service.approvals.consume(service, checked);
    }
    let result = object(json!({"role_id": id}));
    manager.finish_role_removal(
        service,
        &mut store,
        &role,
        None,
        (
            by,
            approval.is_some() && is_person(&receipt.request.principal),
        ),
        Some((&receipt, &progress, &result)),
    )?;
    Ok(Some(result))
}

pub(super) fn role_receipt(
    receipt: &Receipt,
    row: &TerminalRecord,
    role: &AdapterRole,
    task: Option<String>,
) -> Receipt {
    let mut scoped = scoped_receipt(receipt, row, task);
    scoped.request.target = Some(OperationTarget {
        kind: "role".into(),
        id: role.id.clone(),
    });
    scoped
}

fn finish_role_failure(
    service: &Service,
    store: &SharedStore,
    receipt: &Receipt,
    progress: &OperationProgress,
    result: Result<JsonObject>,
) -> Result<JsonObject> {
    let Err(mut failure) = result else {
        return result;
    };
    if !failure.admitted {
        failure.admitted = true;
        let mut store = store.lock().expect("store poisoned");
        settle(
            &mut store,
            receipt,
            progress,
            &Completion::Failed(wire_failure(failure.clone())),
            &[],
        )?;
        publish_receipt(service, &store, receipt)?;
    }
    Err(failure)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn task_dispatch_for_start(
    store: &Store,
    caller: &crate::ipc::Caller,
    args: &crate::wire::tasks::TaskAssignArgs,
    task: &mut crate::store::tasks::TaskRecord,
    role: &AdapterRole,
    terminal: &TerminalRecord,
    subject: Option<crate::wire::tasks::TaskSubject>,
    review_pool: Option<&crate::tasks::independence::Pool>,
    review_manifest: Option<&crate::git::ReviewManifest>,
    checks: bool,
) -> Result<crate::tasks::chain::DispatchPlan> {
    use crate::{tasks::chain, wire::tasks::TaskHolder};
    chain::dispatch(
        store,
        task,
        chain::Dispatch {
            caller,
            op: "agent.start",
            args,
            to: TaskHolder::Role {
                role_id: role.id.clone(),
            },
            role: Some(role),
            launch: Some(terminal),
            subject,
            review_pool,
            review_manifest,
            checks,
            at: now(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adapter review B3: Resume looks for a Qwen session where Qwen's settings keep it.
    #[test]
    fn a_qwen_resume_looks_in_the_runtime_directory_the_settings_name() {
        let root = tempfile::tempdir().unwrap();
        let (owner, cwd) = (root.path().join("owner"), root.path().join("work"));
        let account = root.path().join("account-home");
        std::fs::create_dir_all(&account).unwrap();
        let env = Environment::new();
        let home = |account_home: Option<&Path>, env: &Environment| {
            resume_home(AccountClient::QwenCode, env, &cwd, &owner, account_home)
        };
        assert_eq!(home(None, &env), owner.join(".qwen"));
        assert_eq!(home(Some(&account), &env), account);

        // Written as JSON, so a Windows path's backslashes are escaped and the file still parses.
        std::fs::write(
            account.join("settings.json"),
            serde_json::json!({"advanced": {"runtimeOutputDir": root.path().join("runtime")}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(home(Some(&account), &env), root.path().join("runtime"));

        // The environment outranks the setting, and may be relative to the working directory.
        let mut env = Environment::new();
        env.set("QWEN_RUNTIME_DIR", "rel/runtime");
        assert_eq!(home(Some(&account), &env), cwd.join("rel/runtime"));

        // Claude Code's sessions stay under its account home.
        assert_eq!(
            resume_home(
                AccountClient::ClaudeCode,
                &env,
                &cwd,
                &owner,
                Some(&account)
            ),
            account
        );
        assert_eq!(
            resume_home(AccountClient::ClaudeCode, &env, &cwd, &owner, None),
            owner.join(".claude")
        );
    }

    /// Fix round 2 B6: the relaunch path resumes a verified Codex session. The rollout is found
    /// under the account's `CODEX_HOME`, the plan runs `codex resume <id>`, and the generation binds
    /// only on the admitted report of the expected id; another id leaves it unverified.
    #[test]
    fn a_verified_codex_session_resumes_and_binds_on_the_expected_id() {
        use crate::{
            agents::{
                claude::{LaunchAccount, LaunchRequest},
                codex_binding,
            },
            wire::agents::{AdapterBoundBy, AdapterReportSource, AdapterVerification, ReportArgs},
        };

        let root = tempfile::tempdir().unwrap();
        let (owner, cwd) = (root.path().join("owner"), root.path().join("work"));
        let account_home = root.path().join("account-home");
        let id = "019c0000-0000-7000-8000-0000000000c1";
        let day = account_home.join("sessions/2026/12/11");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join(format!("rollout-2026-12-11T10-00-00-{id}.jsonl")),
            format!(
                "{}\n",
                json!({"type": "session_meta", "payload": {"id": id}})
            ),
        )
        .unwrap();
        let session = AdapterSession {
            client: AccountClient::Codex,
            id: Some(id.into()),
            bound_by: Some(AdapterBoundBy::Launch),
            verification: AdapterVerification::Verified,
            resumable: true,
            bound_at: None,
        };
        let role = AdapterRole {
            refused_starts: Vec::new(),
            local: None,
            session: Some(session.clone()),
            ..serde_json::from_value(json!({
                "id": "019c0000-0000-7000-8000-0000000000c2",
                "project_id": "019c0000-0000-7000-8000-0000000000c3",
                "key": "dev",
                "title": "Dev",
                "client": "codex",
                "history": [],
                "state": "ended",
                "created_at": "2026-12-11T10:00:00.000Z",
                "updated_at": "2026-12-11T10:00:00.000Z"
            }))
            .unwrap()
        };
        let binding = verified_binding(&role).unwrap();
        let env = Environment::new();
        let home = resume_home(
            AccountClient::Codex,
            &env,
            &cwd,
            &owner,
            Some(&account_home),
        );
        assert_eq!(home, account_home);
        assert_eq!(
            resume_home(AccountClient::Codex, &env, &cwd, &owner, None),
            owner.join(".codex")
        );
        check_transcript(&home, binding).unwrap();
        let mut gone = binding.clone();
        gone.id = Some("019c0000-0000-7000-8000-0000000000c9".into());
        assert!(check_transcript(&home, &gone).is_err());

        let account = LaunchAccount {
            account_id: "019c0000-0000-7000-8000-0000000000c4".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: root.path().join("codex"),
            home: Some(account_home.clone()),
            client_version: None,
        };
        let forwarder = root.path().join("ade-core");
        let generation_dir = root.path().join("generation");
        let request = |resume| LaunchRequest {
            terminal_id: "019c0000-0000-7000-8000-0000000000c5",
            role_id: &role.id,
            generation: 2,
            cwd: &cwd,
            owner_home: &owner,
            account: &account,
            resume,
            model: None,
            effort: None,
            prompt: Some("go on"),
            title: "Dev",
            forwarder: &forwarder,
            generation_dir: &generation_dir,
        };
        let plan =
            crate::agents::codex::launch(request(Some(binding)), Environment::new(), 0).unwrap();
        let args: Vec<String> = plan
            .spec
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let at = args.iter().position(|arg| arg == "resume").unwrap();
        assert_eq!(args[at + 1], id);
        assert_eq!(&args[at + 2..], ["--", "go on"]);
        assert_eq!(plan.generation.home, account_home);
        assert_eq!(plan.recorded["session_mode"], "resume");
        let pending = &plan.generation.binding;
        assert_eq!(pending.session_mode, AdapterSessionMode::Resume);
        assert_eq!(pending.session.id.as_deref(), Some(id));
        assert_eq!(pending.session.verification, AdapterVerification::Pending);

        // An unverified or another client's session is refused before any spawn.
        let mut unverified = session.clone();
        unverified.verification = AdapterVerification::Unverified;
        assert!(
            crate::agents::codex::launch(request(Some(&unverified)), Environment::new(), 0)
                .is_err()
        );

        let report = |session_id: &str| ReportArgs {
            terminal_id: "019c0000-0000-7000-8000-0000000000c5".into(),
            generation: 2,
            source: AdapterReportSource::CodexHook,
            event: Some("SessionStart".into()),
            payload: json!({"session_id": session_id, "source": "resume"})
                .as_object()
                .unwrap()
                .clone(),
            truncated: false,
            payload_bytes: 2,
            host: None,
        };
        let mut resumed = plan.generation;
        assert!(codex_binding::observe(&mut resumed, &report(id), 1));
        assert_eq!(
            resumed.binding.session.verification,
            AdapterVerification::Verified
        );
        assert_eq!(resumed.binding.session.id.as_deref(), Some(id));

        let mut other = crate::agents::codex::launch(request(Some(binding)), Environment::new(), 0)
            .unwrap()
            .generation;
        assert!(codex_binding::observe(
            &mut other,
            &report("019c0000-0000-7000-8000-0000000000c9"),
            1
        ));
        assert_eq!(
            other.binding.session.verification,
            AdapterVerification::Unverified
        );
    }

    /// A creation's start can follow the removal of its saved role (ADE-1191): it is refused with
    /// no role under the key, and with the person's own role there.
    #[test]
    fn a_creations_start_of_a_removed_role_makes_no_role_and_leaves_the_persons() {
        use ade_platform::fake::{FakeConfig, platform};

        use crate::{store::OperationRequest, wire::common::AuthScheme};

        const PROJECT: &str = "019c0000-0000-7000-8000-0000000000e1";
        const SAVED: &str = "019c0000-0000-7000-8000-0000000000e2";
        const OWN: &str = "019c0000-0000-7000-8000-0000000000e3";
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let path = root.path().canonicalize().unwrap().join("project");
        let git = path.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        let paths = platform.paths.as_ref();
        let project = ProjectRecord {
            id: PROJECT.into(),
            key: "project".into(),
            name: "project".into(),
            path: path.to_string_lossy().into_owned(),
            canonical_path: paths.canonicalize(&path).unwrap(),
            file_id: paths.file_id(&path).unwrap(),
            common_dir: paths.canonicalize(&git).unwrap(),
            common_dir_file_id: paths.file_id(&git).unwrap(),
            default_branch: Some("main".into()),
            state: crate::wire::projects::ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: 1,
            updated_at: 1,
            removed_at: None,
        };
        let role = |id: &str| -> AdapterRole {
            serde_json::from_value(json!({
                "id": id,
                "project_id": PROJECT,
                "key": "pm",
                "title": "PM",
                "client": "claude_code",
                "history": [],
                "state": "never_started",
                "created_at": "2026-12-11T10:00:00.000Z",
                "updated_at": "2026-12-11T10:00:00.000Z"
            }))
            .unwrap()
        };
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(platform.paths.as_ref(), &guard).unwrap(),
        ));
        store
            .lock()
            .unwrap()
            .apply(&[
                Change::PutProject(&project),
                Change::SetAgentMode {
                    project: PROJECT,
                    mode: AdapterAgentMode::Team,
                },
                Change::PutWaitingRole {
                    role: &role(SAVED),
                    standing: None,
                    first_prompt: Some("The saved brief."),
                    at: 1,
                },
                Change::RemoveWaitingRole {
                    role: SAVED,
                    by: None,
                    at: 2,
                },
            ])
            .unwrap();
        let projects = platform.paths.canonicalize(root.path()).unwrap();
        let service = Arc::new(
            Service::new(
                platform,
                guard,
                projects,
                crate::ipc::default_limits(),
                Manager::new(4096, 10, Duration::from_secs(1)),
            )
            .unwrap(),
        );
        *service.store.write().unwrap() = Some(store.clone());
        let args: StartArgs = serde_json::from_value(json!({
            "project_id": PROJECT,
            "role": {"key": "pm", "title": "PM"},
            "client": "claude_code",
            "account_id": "019c0000-0000-7000-8000-0000000000e4",
            "prompt": "The saved brief."
        }))
        .unwrap();
        let refused = || {
            let roles = || store.lock().unwrap().roles(Some(PROJECT), true).unwrap();
            let before = roles();
            let receipt = Receipt {
                request: OperationRequest {
                    op: "agent.start".into(),
                    op_id: Uuid::now_v7(),
                    args_hash: [0; 32],
                    target: None,
                    scope: Default::default(),
                    principal: Principal {
                        kind: PrincipalKind::Owner,
                        via: AuthScheme::Peer,
                        role_id: None,
                        project_id: None,
                        generation: None,
                        device_id: None,
                        set: None,
                        session: None,
                    },
                    core_instance: service.status_data().core.instance_id,
                },
            };
            let cause = service
                .pty
                .start_saved_role(&service, &store, &receipt, &args, false, Some(SAVED))
                .unwrap_err();
            assert_eq!(cause.code, ErrorCode::Conflict, "{cause:?}");
            assert_eq!(
                cause.message,
                "The saved role no longer waits for its first start"
            );
            assert!(!cause.admitted);
            assert_eq!(roles(), before);
        };

        // No role under the key: none is made.
        refused();

        // The person's own role under the key stays as it is, with its brief.
        store
            .lock()
            .unwrap()
            .apply(&[Change::PutWaitingRole {
                role: &role(OWN),
                standing: None,
                first_prompt: Some("The person's brief."),
                at: 3,
            }])
            .unwrap();
        refused();
        assert_eq!(
            store.lock().unwrap().first_prompt(OWN).unwrap().as_deref(),
            Some("The person's brief.")
        );
    }
}
