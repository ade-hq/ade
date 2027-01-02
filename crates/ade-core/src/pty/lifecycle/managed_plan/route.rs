//! The account of a start, a relaunch or a replacement in a project with a plan (accounts.md
//! 3.4): the person's choice, then the account the session lives on while it has room, then the
//! plan's pick. A move at a limit and a recovery do not come here: nobody pressed anything.

use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

use super::super::{
    Receipt, moves,
    roles::{self, window_close},
};
use super::*;
use crate::{
    accounts::{
        self,
        gate::{self, Gates, StartLimitCheck},
        moves::TargetRequest,
    },
    pty::standing::by_core,
    store::Change,
    wire::{
        accounts::{
            AccountBinding, AccountGateStop, AccountSignIn, LimitGateKind, Payer, ResolvedBy,
            parse_limit_timestamp,
        },
        agents::{AdapterSessionMode, RelaunchArgs},
        common::Principal,
        projects::ProjectOrigin,
    },
};

/// The evaluator's reason for an account without room.
pub(super) const NO_ROOM: &str = "no_room";

/// What a launch does to a choice of the person: the role's account (accounts.md 3.4) or its client
/// (pick.md, "The client a person chose").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::pty::lifecycle) enum Choice {
    #[default]
    Keep,
    /// The person named it.
    Person,
    /// The person went back to the plan.
    Plan,
}

impl Choice {
    /// Only the owner and their phone choose. An agent's request never changes the choice.
    pub fn of(principal: &Principal, named: bool, by_plan: bool) -> Self {
        if !is_person(principal) {
            Self::Keep
        } else if by_plan {
            Self::Plan
        } else if named {
            Self::Person
        } else {
            Self::Keep
        }
    }

    /// The launch's own write. `saves`: the request named the account.
    pub fn change<'a>(
        self,
        role: &'a str,
        account: Option<&'a AccountBinding>,
        saves: bool,
    ) -> Option<Change<'a>> {
        let named = account.filter(|account| account.resolved_by == ResolvedBy::Explicit);
        match self {
            Self::Plan => Some(Change::ClearRoleAccounts(role)),
            Self::Person => named.map(|binding| Change::ChooseRoleAccount { role, binding }),
            Self::Keep => named
                .filter(|_| saves)
                .map(|binding| Change::PutRoleAccount { role, binding }),
        }
    }
}

/// The account one press starts on.
pub(in crate::pty::lifecycle) struct Route {
    pub account_id: String,
    pub client: AccountClient,
    /// The plan chose it. Without one it is the person's choice or the session's own account.
    pub pick: Option<Arc<Pick>>,
    /// The person did not choose it, so it must not bring extra charges.
    pub non_metered: bool,
    /// The plan or a move has asked right now who pays there.
    pub asked: bool,
    /// This press already asked for the selected account's charge and limit reading.
    pub charge_read: bool,
    /// Nobody chose it, and the plan does not take it by itself either (`unchecked_account`).
    pub open: bool,
    pub own_antigravity: Option<AntigravityReading>,
}

/// The session a relaunch goes on with, and the account it lives on.
struct Source {
    account_id: String,
    client: AccountClient,
    id: String,
    resumable: bool,
    adapter: Option<crate::claude::Generation>,
    row: TerminalRecord,
}

pub(in crate::pty::lifecycle) struct Press {
    role: AdapterRole,
    plan: Option<EffectiveAccountPlan>,
    threshold_stop: Option<AccountGateStop>,
    choice: Option<(AccountClient, String)>,
    cwd: PathBuf,
    /// The client and the model the request names stay, and the plan picks the account.
    client: Option<AccountClient>,
    model: Option<String>,
    effort: Option<String>,
    source: Option<Source>,
    /// The request sets the dialogue mode, which a move to another home does not take.
    managed: bool,
    /// "Restart and go on" brings the session back as it was: its own account or none.
    stays: bool,
    /// A person made this press.
    by_person: bool,
    /// If the plan picks the account for this person's resume, check its last stop.
    requested_plan_resume: bool,
    /// Absent for a preview, which asks nobody.
    asks: Option<Principal>,
    /// The account on which the role's agent stands at a usage limit whose reset lies ahead.
    full: Option<String>,
    /// Absent for a preview, which writes nothing.
    asked: Option<Asked>,
    /// `Gates::Pressed` for a preview: it answers for the person's press.
    gates: Gates,
    /// The session account named in the person's limit confirmation.
    confirmed_account: Option<String>,
    person_named_account: Option<String>,
    asker: Asker,
    /// An agent asked for the start and no person: the client says first who pays.
    unpressed: bool,
}

/// The person's choice, looked at for this press.
struct Chosen {
    client: AccountClient,
    account_id: String,
    /// Whether this press can use it: a session cannot go to every account.
    applies: bool,
    charge_read: bool,
    refusal: Option<super::super::Failure>,
}

/// Compare the account a form showed with the one that would start (accounts.md 3.4).
pub(in crate::pty::lifecycle) fn shown(
    expected: Option<&str>,
    account: Option<&str>,
) -> Result<()> {
    match expected {
        Some(expected) if account != Some(expected) => Err(error(
            ErrorCode::Conflict,
            "The account changed since it was shown",
            true,
            json!({
                "reason": "account_changed",
                "expected_account_id": expected,
                "account_id": account,
            }),
        )),
        _ => Ok(()),
    }
}

/// A person's resume can name a saved choice by confirming its identity.
pub(in crate::pty::lifecycle) fn person_named_relaunch<'a>(
    args: &'a RelaunchArgs,
    principal: &Principal,
    saved: Option<&(AccountClient, String)>,
) -> Option<&'a str> {
    if !is_person(principal)
        || args.by_plan
        || args.go_on.is_some()
        || args.recovery_revision.is_some()
        || args.handover.is_some()
        || args.local.is_some()
    {
        return None;
    }
    args.account_id.as_deref().or_else(|| {
        let expected = args.expect_account_id.as_deref()?;
        let (client, account) = saved?;
        (args.session == AdapterSessionMode::Resume
            && expected == account.as_str()
            && args.client.is_none_or(|wanted| wanted == *client))
        .then_some(expected)
    })
}

/// An expected account alone names the account only for this stopped conversation.
pub(in crate::pty::lifecycle) fn threshold_continue(
    store: &Store,
    args: &RelaunchArgs,
    principal: &Principal,
) -> Result<Option<AccountGateStop>> {
    if !is_person(principal)
        || args.session != AdapterSessionMode::Resume
        || args.account_id.is_some()
        || args.by_plan
        || args.go_on.is_some()
        || args.recovery_revision.is_some()
        || args.handover.is_some()
        || args.local.is_some()
    {
        return Ok(None);
    }
    let Some(expected) = args.expect_account_id.as_deref() else {
        return Ok(None);
    };
    let role = roles::live_role(store, &args.role_id)?;
    let row = roles::role_terminal(store, &role)?;
    if row.generation != args.expect_generation
        || row.state != crate::wire::terminals::State::Exited
    {
        return Ok(None);
    }
    let Some(generation) = store
        .claude_generation(&row.id, row.generation)
        .map_err(store_failure)?
    else {
        return Ok(None);
    };
    let Some(stop) = generation
        .binding
        .gate_stop
        .filter(|stop| stop.gate == LimitGateKind::ProjectThreshold)
    else {
        return Ok(None);
    };
    let binding = roles::verified_binding(&role)?;
    if binding.client != generation.binding.session.client
        || binding.verification != generation.binding.session.verification
        || binding.id != generation.binding.session.id
        || args.client.is_some_and(|client| client != binding.client)
    {
        return Ok(None);
    }
    let account = store
        .claude_account(&row.id, row.generation)
        .map_err(store_failure)?
        .filter(|account| account.client == binding.client);
    let source = roles::roles_approval::resume_source(store, &row, binding)?;
    shown(Some(expected), source.as_deref())?;
    Ok(account
        .filter(|account| account.account_id == expected)
        .map(|_| stop))
}

/// Whether a press on this role is routed: its project has a plan, or the request asks for one.
/// Every other launch keeps its own order of checks.
pub(in crate::pty::lifecycle) fn concerns(store: &Store, args: &RelaunchArgs) -> Result<bool> {
    if args.local.is_some() {
        return Ok(false);
    }
    if args.by_plan {
        return Ok(true);
    }
    match store.role(&args.role_id).map_err(store_failure)? {
        // A role that stays on its server has no account to route; one that leaves it has.
        Some(role)
            if role.local.is_some() && args.handover.is_none() && args.account_id.is_none() =>
        {
            Ok(false)
        }
        Some(role) => Ok(read(store, &role.project_id)?.is_some()),
        None => Ok(false),
    }
}

/// The refusal of `by_plan` in a project without a plan.
pub(in crate::pty::lifecycle) fn no_plan() -> super::super::Failure {
    error(
        ErrorCode::Conflict,
        "The project has no account plan",
        true,
        json!({"reason": "no_account_plan"}),
    )
}

/// The person's choice cannot start: it is never replaced in silence, so the refusal says that
/// the account is theirs, and the form offers the plan or another account.
fn refused_choice(
    mut cause: super::super::Failure,
    role: &str,
    account: &str,
) -> super::super::Failure {
    let reason = reason_of(&cause);
    let details = &mut cause.details;
    details.insert("reason".into(), json!(reason));
    details.insert("chosen_by".into(), json!("person"));
    details.insert("role_id".into(), json!(role));
    details.insert("account_id".into(), json!(account));
    cause
}

fn unusable(account: &str, reason: &str) -> super::super::Failure {
    error(
        ErrorCode::AccountUnusable,
        "The selected account cannot start",
        false,
        json!({"account_id": account, "reason": reason}),
    )
}

/// A live subscription check belongs to one account and one press, including its retries.
#[derive(Clone)]
pub(in crate::pty::lifecycle) struct ConfirmedPayer {
    account: AccountRecord,
    codex_revision: u64,
    claude_token: bool,
    pub(in crate::pty::lifecycle) claude_sign_in: Option<AccountSignIn>,
}

impl ConfirmedPayer {
    pub(in crate::pty::lifecycle) fn new(store: &Store, account: AccountRecord) -> Self {
        let codex_revision = store.codex_payer_revision(&account.account.id);
        Self {
            account,
            codex_revision,
            claude_token: false,
            claude_sign_in: None,
        }
    }

    pub(in crate::pty::lifecycle) fn recheck(
        &self,
        service: &Service,
        store: &Store,
        id: &str,
        gates: Gates,
    ) -> Result<()> {
        shown(Some(&self.account.account.id), Some(id))?;
        let row = store
            .account(id)
            .map_err(crate::store::dispatch_journal::at!())?
            .ok_or_else(changed)?;
        self.recheck_account(service, store, &row, gates)
    }

    pub(in crate::pty::lifecycle) fn recheck_account(
        &self,
        service: &Service,
        store: &Store,
        row: &AccountRecord,
        gates: Gates,
    ) -> Result<()> {
        self.recheck_registration(row)?;
        service.require_account_home(row)?;
        let id = &row.account.id;
        let sign_in = &row.account.sign_in;
        let proved = &self.account.account.sign_in;
        if row.account.client == AccountClient::Codex {
            if !store.codex_quota_scope_matches(row, Some(self.codex_revision))
                || !accounts::extra_usage::same_codex_payer(proved, sign_in)
            {
                return Err(confirmed_codex_payer_changed(id, gates));
            }
        } else if sign_in.state != proved.state
            || sign_in.method != proved.method
            || service.signed_in_by_token(row) != self.claude_token
            || service.accounts.proofs.names_a_key(row)
        {
            return Err(unusable(id, "billing_unverified"));
        }
        Ok(())
    }

    fn recheck_registration(&self, row: &AccountRecord) -> Result<()> {
        let before = &self.account;
        let id = &row.account.id;
        shown(Some(&before.account.id), Some(id))?;
        if row.account.client != before.account.client
            || row.account.kind != before.account.kind
            || row.file_id != before.file_id
            || row.canonical != before.canonical
            || row.profile_retired
        {
            return Err(changed());
        }
        Ok(())
    }
}

fn confirmed_codex_payer_changed(id: &str, gates: Gates) -> super::super::Failure {
    match gates {
        Gates::PressedAtUnknown(_) => accounts::unknown_limit::retry(),
        _ => unusable(id, "reading_unknown"),
    }
}

pub(in crate::pty::lifecycle) fn asks_confirmed_payer(client: AccountClient, gates: Gates) -> bool {
    gates.confirmation_pointer().is_some()
        && matches!(client, AccountClient::Codex | AccountClient::ClaudeCode)
}

impl PressedCharges {
    pub(in crate::pty::lifecycle) fn keep_confirmed_payer(&mut self, payer: ConfirmedPayer) {
        *self.confirmed_payer.get_mut() = Some(payer);
    }

    pub(in crate::pty::lifecycle) fn confirmed_payer(&self) -> Option<ConfirmedPayer> {
        self.confirmed_payer.borrow().clone()
    }

    pub(in crate::pty::lifecycle) fn check_confirmed_payer(
        &self,
        service: &Service,
        db: &SharedStore,
        (client, id): (AccountClient, &str),
        cwd: &Path,
        gates: Gates,
    ) -> Result<()> {
        if asks_confirmed_payer(client, gates) {
            self.ask_pressed_payer(service, db, (client, id), cwd, gates)?;
        }
        Ok(())
    }

    fn ask_pressed_payer(
        &self,
        service: &Service,
        db: &SharedStore,
        (client, id): (AccountClient, &str),
        cwd: &Path,
        gates: Gates,
    ) -> Result<()> {
        let confirming = gates.confirmation_pointer().is_some();
        let mut payer = {
            let store = db.lock().expect("store poisoned");
            gate::refuse_held(&store, id)?;
            if let Some(proved) = self.confirmed_payer.borrow().as_ref() {
                return proved.recheck(service, &store, id, gates);
            }
            let account = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(changed)?;
            if account.account.client != client {
                return Err(changed());
            }
            ConfirmedPayer::new(&store, account)
        };
        if client == AccountClient::ClaudeCode && confirming {
            payer.claude_token = match gates {
                Gates::PressedAtUnknown(press) => press.claude_token,
                _ => service.signed_in_by_token(&payer.account),
            };
        }
        let env = billing_environment(service, client)?;
        let answer = self.wait.with_time(|until| match client {
            AccountClient::ClaudeCode => service
                .check_pressed_own_claude_payer(&payer.account, cwd, &env, until)
                .map(|(sign_in, plan)| (Some(sign_in), plan)),
            _ => service
                .check_pressed_own_codex_payer(&payer.account, cwd, &env, until)
                .map(|same| (None, same)),
        });
        let claude_sign_in = match answer {
            Err(accounts::moves::RouteFailure::Wait(_)) => return Err(payer_unanswered(id)),
            Err(accounts::moves::RouteFailure::GiveUp(_)) => {
                return Err(unusable(id, "billing_unverified"));
            }
            Ok((None, false)) if confirming => {
                return Err(confirmed_codex_payer_changed(id, gates));
            }
            Ok((Some(_), plan)) if confirming && plan == payer.claude_token => {
                return Err(unusable(id, "billing_unverified"));
            }
            Ok((sign_in, _)) => sign_in,
        };
        if confirming {
            let store = db.lock().expect("store poisoned");
            let current = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(changed)?;
            if claude_sign_in.is_some() {
                // The answer may have brought the saved sign-in up to date. Keep the account
                // registration fence from before the question and use the new row for sign-in.
                payer.recheck_registration(&current)?;
                payer.account = current.clone();
                payer.claude_sign_in = claude_sign_in;
            }
            payer.recheck_account(service, &store, &current, gates)?;
            payer.account = current;
            *self.confirmed_payer.borrow_mut() = Some(payer);
        }
        Ok(())
    }
}

/// Whether the account cannot start now, unlike a failure to find that out.
pub(super) fn stands_in_the_way(cause: &super::super::Failure) -> bool {
    matches!(
        cause.code,
        ErrorCode::AccountUnusable
            | ErrorCode::MeteredTarget
            | ErrorCode::MoveNotSupported
            | ErrorCode::NoMoveTarget
            | ErrorCode::NotFound
            | ErrorCode::NotResumable
    )
}

/// The checks of a start on a named account: its hold, home, sign-in and gates. A preview reads
/// what is stored and asks no vendor.
pub(super) fn startable(
    service: &Service,
    db: &SharedStore,
    project: &str,
    (client, account): (AccountClient, &str),
    (preview, gates): (bool, Gates),
) -> Result<bool> {
    startable_with_read(
        service,
        db,
        project,
        (client, account),
        (preview, gates),
        StartLimitCheck::default(),
    )
}

fn startable_with_read(
    service: &Service,
    db: &SharedStore,
    project: &str,
    (client, account): (AccountClient, &str),
    (preview, gates): (bool, Gates),
    prior_read: StartLimitCheck<'_>,
) -> Result<bool> {
    let unaskable = {
        let store = db.lock().expect("store poisoned");
        gate::refuse_held(&store, account)?;
        let row = store.account(account).map_err(store_failure)?;
        row.is_some_and(|row| duty::cannot_be_asked(&row))
    };
    // A preview drops what is unknown, which a press may learn by asking. Of an account that
    // nobody can ask there is nothing to learn: the form shows what the press will judge.
    let stored = preview && !(gates.asked() && unaskable);
    service.resolve_account_gated(
        &ResolveArgs {
            client,
            account_id: Some(account.into()),
            role_id: None,
            project_id: Some(project.into()),
        },
        Gates::Skipped,
        // The launch looks for its own program.
        true,
    )?;
    if stored {
        service.plan_start_gates(account, Some(project))?;
        Ok(false)
    } else {
        service.check_start_gates_with_read(account, Some(project), gates, prior_read)
    }
}

/// The same for a form, by the plan that it shows and that nobody has saved yet.
pub(super) fn startable_by_draft(
    service: &Service,
    db: &SharedStore,
    (project, draft): (&str, &AccountPlan),
    (client, account): (AccountClient, &str),
) -> Result<()> {
    gate::refuse_held(&db.lock().expect("store poisoned"), account)?;
    let args = ResolveArgs {
        client,
        account_id: Some(account.into()),
        role_id: None,
        project_id: Some(project.into()),
    };
    service.resolve_account_gated(&args, Gates::Skipped, true)?;
    service.draft_start_gates(account, (project, draft))
}

/// The checks of a start on the account the person chose earlier.
pub(in crate::pty::lifecycle) fn check_choice(
    service: &Service,
    db: &SharedStore,
    (project, role): (&str, &str),
    (client, account): (AccountClient, &str),
    gates: Gates,
    prior_read: StartLimitCheck<'_>,
) -> Result<bool> {
    let (to, how) = ((client, account), (false, gates));
    startable_with_read(service, db, project, to, how, prior_read).map_err(|cause| {
        if stands_in_the_way(&cause) {
            refused_choice(cause, role, account)
        } else {
            cause
        }
    })
}

/// Whether somebody other than the person and adehq itself asked for this start.
pub(in crate::pty::lifecycle) fn asked_by_an_agent(principal: &Principal) -> bool {
    !is_person(principal) && !by_core(principal)
}

/// That who pays was asked before a start (accounts.md 4.4). An approval cannot be made without it, so
/// no road to a start goes past the question.
#[derive(Clone, Copy)]
pub(in crate::pty::lifecycle) enum PayerAsked {
    Elsewhere,
    /// The client did not say, and the person decides.
    Unanswered,
    /// A named Antigravity start needs the person's word where its subscription is unproven.
    AntigravityUnanswered,
}

impl PayerAsked {
    /// The plan or the move has just asked, the person or adehq itself starts, or the start has no
    /// account of ours.
    pub const ELSEWHERE: Self = Self::Elsewhere;

    pub fn paid_elsewhere(self, service: &Service) -> Option<crate::wire::accounts::PaidElsewhere> {
        use crate::wire::accounts::PaidElsewhere;

        match self {
            Self::Elsewhere => None,
            Self::Unanswered => Some(PaidElsewhere::unnamed()),
            Self::AntigravityUnanswered => {
                let mut payer = PaidElsewhere::unnamed();
                if crate::agents::antigravity::adc_enabled(service.platform.paths.home())
                    .unwrap_or(false)
                {
                    payer.path = Some("~/.gemini/config/config.json".into());
                }
                Some(payer)
            }
        }
    }
}

/// The one question before every start that an agent asks for: who is signed in on its account now. A
/// key can have been signed in outside adehq since the last answer, and neither the person's choice of
/// the account nor an agent's word is a consent to pay with it. Called last, before the approval's
/// terms are read and before a running agent is stopped, with no store lock held.
///
/// In a project with a plan a silent client starts nobody. Without one there is no other account to
/// go to, so after a second question the person is asked.
pub(in crate::pty::lifecycle) fn ask_payer(
    service: &Service,
    db: &SharedStore,
    asks: &Principal,
    (project, account): (&str, &str),
    cwd: &Path,
) -> Result<PayerAsked> {
    if !asked_by_an_agent(asks) {
        return Ok(PayerAsked::ELSEWHERE);
    }
    let (row, planned) = {
        let store = db.lock().expect("store poisoned");
        let row = store
            .account(account)
            .map_err(crate::store::dispatch_journal::at!())?;
        (row, read(&store, project)?.is_some())
    };
    let row = row.ok_or_else(changed)?;
    let env = moves::billing_environment(service, row.account.client)?;
    let silent = |told: &Result<()>| told.as_ref().is_err_and(accounts::moves::no_answer);
    // The second question is held to the time that a start has for the accounts of a plan.
    let mut walk = Walk::begins(service, true);
    let questions = if planned { 1 } else { 2 };
    let mut told = Ok(());
    for _ in 0..questions {
        if walk.over() {
            break;
        }
        told = service.ask_agents_payer(&row, cwd, &env);
        if !silent(&told) {
            break;
        }
    }
    if !planned && silent(&told) {
        return Ok(PayerAsked::Unanswered);
    }
    told.map(|()| PayerAsked::ELSEWHERE).map_err(|cause| {
        let cause = unanswered(cause, account);
        if cause.code == ErrorCode::NoMoveTarget {
            // The words of a start on an account in which nobody is signed in.
            unusable(account, "signed_out")
        } else {
            cause
        }
    })
}

/// The words for a client that did not say who is signed in. It can answer the next time.
pub(in crate::pty::lifecycle) fn unanswered(
    cause: super::super::Failure,
    account: &str,
) -> super::super::Failure {
    if accounts::moves::no_answer(&cause) {
        payer_unanswered(account)
    } else {
        cause
    }
}

/// Why nobody starts on the person's choice.
fn choice_refusal(
    cause: super::super::Failure,
    role: &str,
    account: &str,
) -> super::super::Failure {
    let cause = unanswered(cause, account);
    if stands_in_the_way(&cause) {
        refused_choice(cause, role, account)
    } else {
        cause
    }
}

impl Press {
    /// `None`: the account is the request's own, or the project has no plan, and the launch goes
    /// as it does there. The caller has checked the request's authority.
    pub fn relaunch(
        service: &Service,
        store: &Store,
        receipt: &Receipt,
        args: &RelaunchArgs,
        gates: Gates,
    ) -> Result<Option<Self>> {
        Self::relaunch_with_threshold(service, store, receipt, args, gates, None)
    }

    pub fn relaunch_with_threshold(
        service: &Service,
        store: &Store,
        receipt: &Receipt,
        args: &RelaunchArgs,
        gates: Gates,
        threshold_stop: Option<AccountGateStop>,
    ) -> Result<Option<Self>> {
        if args.by_plan && args.account_id.is_some() {
            return Err(super::super::invalid("/args/by_plan"));
        }
        let role = roles::live_role(store, &args.role_id)?;
        let project = roles::role_project_record(store, &role.project_id)?;
        let plan = if project.origin == ProjectOrigin::Sandbox {
            None
        } else {
            read(store, &role.project_id)?
        };
        if plan.is_none() && threshold_stop.is_none() {
            return if args.by_plan {
                Err(no_plan())
            } else {
                Ok(None)
            };
        }
        if args.account_id.is_some() {
            return Ok(None);
        }
        let request = &receipt.request;
        let asked = Asked::by(store, &request.principal, request.op_id, &role)?;
        let mut press = Self::of(service, store, role, plan)?;
        press.threshold_stop = threshold_stop;
        press.asked = Some(asked);
        press.by_person = super::is_person(&request.principal);
        press.person_named_account =
            person_named_relaunch(args, &request.principal, press.choice.as_ref())
                .map(str::to_owned);
        press.requested_plan_resume = press.by_person && args.session == AdapterSessionMode::Resume;
        press.asks = Some(request.principal.clone());
        press.gates = gates;
        if gates.confirmation_pointer().is_some() {
            press.confirmed_account.clone_from(&args.expect_account_id);
        }
        press.asker = match gates {
            // A press that passes as a move takes no account without a number.
            Gates::Strict | Gates::StrictHandover | Gates::StrictRestore | Gates::Skipped => {
                Asker::Core
            }
            Gates::Asked
            | Gates::AskedOnOwn
            | Gates::Pressed
            | Gates::PressedWithoutFull
            | Gates::PressedWithoutUnknown
            | Gates::PressedWithUnknown
            | Gates::PressedByPlan
            | Gates::PressedAtUnknown(_)
            | Gates::PressedAtFull(_) => Asker::of(store, &request.principal)?,
        };
        press.unpressed = !is_person(&request.principal);
        if args.session == AdapterSessionMode::Resume {
            // A session outside the registered accounts stays where the launch finds it.
            if !press.goes_on(store)? {
                return Ok(None);
            }
        } else {
            press.client = args.client;
        }
        press.model = args.model.clone().flatten();
        press.keep_client(store)?;
        press.effort = args.effort.clone().flatten();
        press.role.patch_profile(args.profile);
        press.managed = args.managed.is_some();
        press.stays = args.go_on.is_some();
        if args.by_plan {
            press.choice = None;
        }
        // What a client cannot do holds on every account, so the plan is not asked about it.
        let client = press.source.as_ref().map(|source| source.client);
        if let Some(client) = client.or(press.client) {
            roles::refuse_profile_client(args.profile, client)?;
            accounts::require_launch_available(client, "agent.start")?;
        }
        Ok(Some(press))
    }

    fn of(
        service: &Service,
        store: &Store,
        role: AdapterRole,
        plan: Option<EffectiveAccountPlan>,
    ) -> Result<Self> {
        let terminal = stored_role_terminal(store, Some(&role))?;
        let cwd = stored_launch_cwd(
            service,
            store,
            &role.project_id,
            Some(&role),
            terminal.as_ref(),
        )?;
        let mut full = None;
        if let Some(row) = &terminal
            && store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?
                .is_some_and(|one| one.stands_until(now()).is_some())
        {
            let held = store.claude_account(&row.id, row.generation);
            full = held.map_err(store_failure)?.map(|one| one.account_id);
        }
        Ok(Self {
            choice: store.role_choice(&role.id).map_err(store_failure)?,
            cwd: cwd.as_path().to_owned(),
            full,
            role,
            plan,
            threshold_stop: None,
            client: None,
            model: None,
            effort: None,
            source: None,
            managed: false,
            stays: false,
            by_person: false,
            requested_plan_resume: false,
            asks: None,
            asked: None,
            gates: Gates::Pressed,
            confirmed_account: None,
            person_named_account: None,
            asker: Asker::Person,
            unpressed: false,
        })
    }

    fn plan(&self) -> &EffectiveAccountPlan {
        self.plan.as_ref().expect("a plan for a routed choice")
    }

    /// A model named without a client is a model of the role's own client. A new session that names
    /// neither stays on the client that a person chose.
    fn keep_client(&mut self, store: &Store) -> Result<()> {
        if self.source.is_none() && self.client.is_none() {
            self.client = match self.model {
                Some(_) => Some(self.role.client),
                None => chosen_client(store, &self.role)?,
            };
        }
        Ok(())
    }

    /// Read the session this press goes on with. `false`: it is on no registered account.
    fn goes_on(&mut self, store: &Store) -> Result<bool> {
        let row = roles::role_terminal(store, &self.role)?;
        let binding = roles::verified_binding(&self.role)?;
        let Some(account_id) = roles::roles_approval::resume_source(store, &row, binding)? else {
            return Ok(false);
        };
        let id = binding
            .id
            .clone()
            .ok_or_else(|| roles::not_resumable("pending"))?;
        self.source = Some(Source {
            account_id,
            client: binding.client,
            id,
            resumable: binding.resumable,
            adapter: store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?,
            row,
        });
        Ok(true)
    }

    /// The conversation selected by the route, for its preview or a limit offer.
    pub fn codex_history(&self) -> Option<roles::CodexHistory> {
        let source = self.source.as_ref()?;
        (source.client == AccountClient::Codex).then(|| {
            roles::CodexHistory::on_account(
                source.account_id.clone(),
                source.id.clone(),
                self.cwd.clone(),
                !source.resumable,
            )
        })
    }

    /// The account this press starts on, or why it starts on none.
    /// `pressed`: one for the whole press, however often it chooses.
    pub fn route(
        &self,
        service: &Service,
        db: &SharedStore,
        rejected: &BTreeSet<String>,
        pressed: &mut PressedCharges,
    ) -> Result<Route> {
        if self.threshold_stop.is_some() {
            let source = self.source.as_ref().ok_or_else(changed)?;
            self.own_account_by_plan(service, db, source, false, pressed)?;
            return Ok(Route {
                account_id: source.account_id.clone(),
                client: source.client,
                pick: None,
                non_metered: true,
                asked: false,
                charge_read: pressed.read(&source.account_id),
                open: false,
                own_antigravity: None,
            });
        }
        let confirmed = self
            .source
            .as_ref()
            .filter(|source| self.confirmed_account.as_ref() == Some(&source.account_id));
        if let Some(source) = confirmed
            && let Some(chosen) = self
                .chosen(service, db, true, pressed)?
                .filter(|choice| choice.applies)
        {
            shown(Some(&source.account_id), Some(&chosen.account_id))?;
        }
        if let Some(source) = self.source.as_ref().filter(|_| self.stays) {
            let unchecked = self.unchecked(service, db)?.is_some();
            // The caller weighs it with the wait that this restart answers (`check_go_on`).
            return Ok(Route {
                account_id: source.account_id.clone(),
                client: source.client,
                pick: None,
                non_metered: !unchecked,
                asked: false,
                charge_read: false,
                open: false,
                own_antigravity: None,
            });
        }
        // A confirmation on the saved choice uses that choice's start checks.
        if let Some(source) = confirmed.filter(|source| {
            self.choice
                .as_ref()
                .is_none_or(|(_, id)| id != &source.account_id)
        }) {
            self.own_account_by_plan(service, db, source, false, pressed)?;
            return Ok(Route {
                account_id: source.account_id.clone(),
                client: source.client,
                pick: None,
                non_metered: true,
                asked: false,
                charge_read: pressed.read(&source.account_id),
                open: false,
                // An explicit consent does not claim subscription-only billing.
                own_antigravity: None,
            });
        }
        if let Some(chosen) = self.chosen(service, db, false, pressed)?
            && chosen.applies
        {
            if let Some(cause) = chosen.refusal {
                return Err(choice_refusal(cause, &self.role.id, &chosen.account_id));
            }
            // A session that goes to another account has just been admitted there by the same question.
            let moves =
                (self.source.as_ref()).is_some_and(|source| source.account_id != chosen.account_id);
            return Ok(Route {
                account_id: chosen.account_id,
                client: chosen.client,
                pick: None,
                non_metered: false,
                asked: moves,
                charge_read: chosen.charge_read,
                open: false,
                own_antigravity: None,
            });
        }
        if let Some(pointer) = self.gates.confirmation_pointer() {
            return Err(super::super::invalid(pointer));
        }
        self.by_plan(service, db, false, rejected.clone(), pressed)
    }

    /// The saved choice a new session can use, before asking the program about payment.
    pub fn new_choice(&self) -> Option<(AccountClient, &str)> {
        let (client, account) = self.choice.as_ref()?;
        (self.source.is_none() && self.client.is_none_or(|wanted| wanted == *client))
            .then_some((*client, account.as_str()))
    }

    fn chosen(
        &self,
        service: &Service,
        db: &SharedStore,
        preview: bool,
        pressed: &mut PressedCharges,
    ) -> Result<Option<Chosen>> {
        let Some((client, account_id)) = self.choice.clone() else {
            return Ok(None);
        };
        let project = self.role.project_id.as_str();
        if !preview
            && asks_confirmed_payer(client, self.gates)
            && match &self.source {
                None => self.client.is_none_or(|wanted| wanted == client),
                Some(source) => source.account_id == account_id,
            }
        {
            shown(self.confirmed_account.as_deref(), Some(&account_id))?;
            pressed
                .check_confirmed_payer(service, db, (client, &account_id), &self.cwd, self.gates)
                .map_err(|cause| choice_refusal(cause, &self.role.id, &account_id))?;
        }
        let (applies, checked) = match &self.source {
            None if self.client.is_some_and(|wanted| wanted != client) => (false, Ok(false)),
            None => {
                let (to, how) = ((client, account_id.as_str()), (preview, self.gates));
                let prior_read = pressed.gate_read(&account_id);
                let checked = startable_with_read(service, db, project, to, how, prior_read);
                (true, checked)
            }
            Some(source) if source.account_id == account_id => {
                let prior_read = StartLimitCheck {
                    person_named_account: self
                        .person_named_account
                        .as_deref()
                        .filter(|id| *id == account_id.as_str()),
                    ..pressed.gate_read(&account_id)
                };
                let checked = self.own_account(service, db, source, preview, prior_read);
                (true, checked)
            }
            Some(source)
                if source.client != client || !self.carries(service, db, &account_id)? =>
            {
                (false, Ok(false))
            }
            Some(source) if preview => {
                let how = (true, self.gates);
                let checked = startable(service, db, project, (client, &account_id), how);
                (true, checked)
            }
            Some(source) => {
                let admitted = service
                    .admit_move_target(&self.target(source, &account_id))
                    .map(|_| false);
                (true, admitted)
            }
        };
        let (charge_read, refusal) = match checked {
            Ok(read) => (read, None),
            Err(cause) if stands_in_the_way(&cause) => (false, Some(cause)),
            Err(cause) => return Err(cause),
        };
        if charge_read {
            pressed.note_gate_read(&account_id);
        }
        Ok(Some(Chosen {
            client,
            account_id,
            applies,
            charge_read,
            refusal,
        }))
    }

    fn target<'a>(&'a self, source: &'a Source, target: &'a str) -> TargetRequest<'a> {
        TargetRequest {
            role_key: &self.role.id,
            source: &source.account_id,
            target,
            client: source.client,
            cwd: &self.cwd,
            project: Some(&self.role.project_id),
            confirm_spend: false,
            billing: None,
            permission: self.role.permission(),
            by_hand: self.by_person && self.choice.as_ref().is_some_and(|(_, id)| id == target),
            by_agent: self.asks.as_ref().is_some_and(asked_by_an_agent),
        }
    }

    /// The session's own account goes on with it while a start there passes: in the person's
    /// choice as it is, by the plan inside the plan and without extra charges.
    fn own_account(
        &self,
        service: &Service,
        db: &SharedStore,
        source: &Source,
        preview: bool,
        prior_read: StartLimitCheck<'_>,
    ) -> Result<bool> {
        let restore_limit = window_close::check_pressed_resume_limit(
            service,
            &db.lock().expect("store poisoned"),
            &source.row,
            self.gates,
        )?;
        let own = (source.client, source.account_id.as_str());
        startable_with_read(
            service,
            db,
            &self.role.project_id,
            own,
            (preview, self.gates),
            prior_read,
        )
        .map_err(|cause| window_close::keep_restore_reason(restore_limit, cause))
    }

    fn own_account_by_plan(
        &self,
        service: &Service,
        db: &SharedStore,
        source: &Source,
        preview: bool,
        pressed: &mut PressedCharges,
    ) -> Result<()> {
        let id = source.account_id.as_str();
        if self
            .plan
            .as_ref()
            .is_some_and(|plan| gate::managed::entry(&plan.plan, id).is_none())
        {
            return Err(unusable(id, "outside_plan"));
        }
        let asks = self.unpressed && !preview;
        let project = self.role.project_id.as_str();
        let confirming = self.gates.confirmation_pointer().is_some();
        let key = |row: &AccountRecord| {
            row.account.payer() == Payer::Key
                || if confirming || self.threshold_stop.is_some() {
                    gate::full_limit_key(service, row)
                } else {
                    !asks && service.accounts.proofs.names_a_key(row)
                }
        };
        let offers = |store: &Store, row: &AccountRecord| -> Result<bool> {
            if preview {
                return Ok(false);
            }
            let at = now();
            Ok(self.gates.direct_press()
                && gate::can_offer_full_confirmation(service, store, row, Some(project), at)
                    .map_err(store_failure)?
                || gate::can_offer_unknown(service, store, row, Some(project), at, self.gates)
                    .map_err(store_failure)?)
        };
        let (row, read_due, refresh_full) = {
            let store = db.lock().expect("store poisoned");
            let row = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(changed)?;
            if key(&row) {
                return Err(unusable(id, "billing_unverified"));
            }
            window_close::check_pressed_resume_limit(service, &store, &source.row, self.gates)?;
            let read_due = !preview
                && !confirming
                && if self.threshold_stop.is_some() {
                    gate::can_ask_limits(&row)
                } else {
                    charge_read_gates(service, &store, &row, project)?.is_some_and(|unknown| {
                        unknown
                            || service.start_verdict(&row) == LimitVerdict::Unknown
                            || service.extra_charges_need_reading(&row)
                    })
                };
            let refresh_full = (confirming || offers(&store, &row)?)
                && gate::refresh_full_before_press(service, &row, now());
            (row, read_due, refresh_full)
        };
        let client = row.account.client;
        let threshold = self.threshold_stop.is_some();
        let live_payer = matches!(client, AccountClient::ClaudeCode | AccountClient::Codex);
        if live_payer && (threshold || confirming && !preview) {
            pressed.ask_pressed_payer(service, db, (client, id), &self.cwd, self.gates)?;
        }
        let mut asked_by_agent = false;
        if threshold {
            if !live_payer && !super::charge_route_verified(service, row, &self.cwd)? {
                return Err(unusable(id, "billing_unverified"));
            }
            if pressed.may_ask(id) && (read_due || refresh_full) {
                // A panel read or a cached sample cannot answer what this press will cost.
                pressed.read_limits_after(service, id.into(), Some(now()));
            }
        } else if self.asker == Asker::Person && pressed.may_ask(id) {
            if refresh_full {
                pressed.read_limits(service, id.into());
            } else if read_due {
                pressed.ask(service, row, &self.cwd)?;
            }
        } else if read_due && asks && !pressed.read(id) {
            let _ = service.read_limits_for_start(id);
            asked_by_agent = true;
        }
        let mut prior_read = pressed.gate_read(id);
        if asked_by_agent {
            prior_read.account = Some(id);
        }
        let (row, can_offer) = {
            let store = db.lock().expect("store poisoned");
            let row = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(changed)?;
            let can_offer = offers(&store, &row)?;
            (row, can_offer)
        };
        if key(&row) {
            return Err(unusable(id, "billing_unverified"));
        }
        if row.account.client == AccountClient::Antigravity {
            billing_route::antigravity_settings(service, &row).map_err(|cause| cause.error(id))?;
        }
        if let Some(stop) = &self.threshold_stop {
            let checked = self.own_account(
                service,
                db,
                source,
                preview,
                StartLimitCheck {
                    person_named_account: Some(id),
                    threshold_stop: Some(stop),
                    ..prior_read
                },
            )?;
            // The vendor gate checks exhaustion. The automatic start reserve does
            // not apply to a person continuing on the named account.
            if checked && !pressed.read(id) {
                pressed.note_gate_read(id);
            }
            return Ok(());
        }
        let mut checked = false;
        if confirming || can_offer {
            // A still-full account reoffers both warnings when the charge terms changed.
            checked = self.own_account(service, db, source, preview, prior_read)?;
        }
        let row = if confirming {
            let store = db.lock().expect("store poisoned");
            let current = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(changed)?;
            let at = now();
            if gate::confirmed_full_at(service, &current, at, self.gates).is_some()
                || gate::confirmed_unknown(service, &store, &current, Some(project), at, self.gates)
                    .map_err(store_failure)?
            {
                if checked && !pressed.read(id) {
                    pressed.note_gate_read(id);
                }
                return Ok(());
            }
            current
        } else {
            row
        };
        if accounts::moves::metered_refusal(&row).is_some() {
            let mut cause = unusable(id, "metered");
            if preview && self.own_charge_only(service, db, source, &row)? {
                cause
                    .details
                    .insert(CHARGE_CHECK.into(), charge_check_value(id));
            }
            return Err(cause);
        }
        if !confirming && !can_offer {
            checked = self.own_account(service, db, source, preview, prior_read)?;
        }
        self.own_room(
            service,
            db,
            source,
            preview || prior_read.account.is_some() || self.asker == Asker::Person,
        )?;
        if checked && self.asker == Asker::Person && !pressed.read(id) {
            pressed.note_gate_read(id);
        }
        if asks {
            // Last, so that nothing waits between the answer and the start.
            self.own_account_pays(service, db, source)?;
        }
        if !preview {
            let store = db.lock().expect("store poisoned");
            let current = store
                .account(id)
                .map_err(store_failure)?
                .ok_or_else(changed)?;
            if key(&current) {
                return Err(unusable(id, "billing_unverified"));
            }
            if accounts::moves::metered_refusal(&current).is_some() {
                return Err(unusable(id, "metered"));
            }
        }
        Ok(())
    }

    fn own_charge_only(
        &self,
        service: &Service,
        db: &SharedStore,
        source: &Source,
        row: &AccountRecord,
    ) -> Result<bool> {
        if !service.extra_charges_need_reading(row)
            || service.start_verdict(row) != LimitVerdict::Room
        {
            return Ok(false);
        }
        let gates = charge_read_gates(
            service,
            &db.lock().expect("store poisoned"),
            row,
            &self.role.project_id,
        )?;
        Ok(gates == Some(false)
            && self
                .own_account(service, db, source, true, StartLimitCheck::default())
                .is_ok())
    }

    /// A key would pay for the session's own account: it does not go on there by the plan. A client
    /// that gives no answer sends the session nowhere.
    fn own_account_pays(&self, service: &Service, db: &SharedStore, source: &Source) -> Result<()> {
        let id = source.account_id.as_str();
        let row = {
            let store = db.lock().expect("store poisoned");
            store.account(id).map_err(store_failure)?
        };
        let row = row.ok_or_else(changed)?;
        moves::check_own_account_pays(service, &row, &source.id, &self.cwd).map_err(|cause| {
            if accounts::moves::no_answer(&cause) {
                payer_unanswered(id)
            } else if stands_in_the_way(&cause) {
                unusable(id, "billing_unverified")
            } else {
                cause
            }
        })
    }

    /// Room on the session's own account by the start bound. A reading that stays unknown sends
    /// the session nowhere: the start gates have already looked at it.
    fn own_room(
        &self,
        service: &Service,
        db: &SharedStore,
        source: &Source,
        preview: bool,
    ) -> Result<()> {
        let id = source.account_id.as_str();
        let read = || {
            let account =
                (db.lock().expect("store poisoned").account(id)).map_err(store_failure)?;
            account.ok_or_else(changed)
        };
        let mut row = read()?;
        if !preview
            && (service.start_verdict(&row) == LimitVerdict::Unknown
                || gate::needs_full_answer(&row, now()))
        {
            let _ = service.read_limits_for_start(id);
            row = read()?;
        }
        if service.start_verdict(&row) != LimitVerdict::Full {
            return Ok(());
        }
        let until = service.start_closed_until(&row, now());
        let mut refusal = unusable(id, NO_ROOM);
        let until = until.map(crate::supervisor::timestamp);
        refusal.details.insert("until".into(), json!(until));
        Err(refusal)
    }

    /// Whether ADE can take the session to that account: the same client, and homes whose history
    /// it can share or carry (accounts.md 5.1, 5.5).
    fn carries(&self, service: &Service, db: &SharedStore, target: &str) -> Result<bool> {
        let Some(source) = &self.source else {
            return Ok(false);
        };
        let Some(adapter) = &source.adapter else {
            return Ok(false);
        };
        match source.client {
            AccountClient::Codex => {}
            AccountClient::ClaudeCode | AccountClient::QwenCode if !self.managed => {}
            _ => return Ok(false),
        }
        let (from, to) = {
            let store = db.lock().expect("store poisoned");
            let account = |id: &str| store.account(id).map_err(store_failure);
            (account(&source.account_id)?, account(target)?)
        };
        let Some((from, to)) = from.zip(to) else {
            return Ok(false);
        };
        Ok(carries_between(service, adapter, &source.id, &from, &to))
    }

    /// The account of a project on all accounts where no checked one can do this work
    /// (`unchecked_account`). A session goes on where it is.
    fn unchecked(
        &self,
        service: &Service,
        db: &SharedStore,
    ) -> Result<Option<(AccountClient, String)>> {
        let plan = &self.plan().plan;
        if plan.accounts.is_none() {
            return Ok(None);
        }
        let (kind, _) = active_route(db, &self.role)?;
        let source = self.source.as_ref();
        if source.is_some_and(|source| gate::managed::entry(plan, &source.account_id).is_none()) {
            return Ok(None);
        }
        let bound = source.map(|source| source.client).or(self.client);
        let store = db.lock().expect("store poisoned");
        let project = (self.role.project_id.as_str(), plan);
        let clients = (bound, Some(self.role.client));
        let own = source.map(|source| source.account_id.as_str());
        let found =
            super::unchecked_account(service, &store, project, kind, clients, own, &self.asker)?;
        let Some(source) = source else {
            return Ok(found);
        };
        let own = store.account(&source.account_id).map_err(store_failure)?;
        let open = own.as_ref().is_some_and(accounts::moves::unchecked);
        Ok(found
            .filter(|_| open)
            .map(|_| (source.client, source.account_id.clone())))
    }

    /// The account without the person's choice: the session's own one while it has room, then the
    /// plan's pick. The pick stands from here on, whatever other account gets better meanwhile.
    fn by_plan(
        &self,
        service: &Service,
        db: &SharedStore,
        preview: bool,
        mut excluded: BTreeSet<String>,
        pressed: &mut super::PressedCharges,
    ) -> Result<Route> {
        if let Some(source) = &self.source {
            let id = &source.account_id;
            if !preview {
                service.refresh_account_key(db, id).map_err(store_failure)?;
            }
            let account = db
                .lock()
                .expect("store poisoned")
                .account(id)
                .map_err(store_failure)?;
            if account.as_ref().is_some_and(|row| {
                service.key_start_issue(row) == Some(roles::recovery::KEY_LOCKED)
            }) {
                return Err(unusable(id, roles::recovery::KEY_LOCKED));
            }
        }
        if !preview {
            let bound = self
                .source
                .as_ref()
                .map(|source| source.client)
                .or(self.client);
            let mut cold = super::PressedCharges::cold_antigravity(
                service,
                &db.lock().expect("store poisoned"),
                &self.plan().plan,
                bound,
            )?;
            // The original session can resume with its proof alone. A new session still
            // needs the models before the plan can pick the account.
            if let Some(source) = &self.source
                && pressed.read(&source.account_id)
            {
                cold.retain(|row| row.account.id != source.account_id);
            }
            pressed.refresh_antigravity(service, &cold);
        }
        let unchecked = loop {
            let unchecked = self.unchecked(service, db)?;
            if preview || self.asker != Asker::Person {
                break unchecked;
            }
            let target = pressed.unchecked_target(
                service,
                &db.lock().expect("store poisoned"),
                &self.role.project_id,
                unchecked.as_ref(),
            )?;
            let Some(target) = target else {
                break unchecked;
            };
            pressed.ask(service, target, &self.cwd)?;
        };
        if let Some((client, account_id)) = unchecked {
            let charge_read = if let Some(source) = &self.source {
                self.own_account(service, db, source, preview, pressed.gate_read(&account_id))?
            } else {
                let to = (client, account_id.as_str());
                if !preview && (self.gates.direct_press() || self.gates == Gates::PressedByPlan) {
                    let (kind, _) = active_route(db, &self.role)?;
                    let store = db.lock().expect("store poisoned");
                    super::refuse_ambiguous_full(
                        service,
                        &store,
                        (&self.role.project_id, &self.plan().plan),
                        (kind, self.client),
                        &account_id,
                        self.gates,
                    )?;
                }
                startable_with_read(
                    service,
                    db,
                    &self.role.project_id,
                    to,
                    (preview, self.gates),
                    pressed.gate_read(&account_id),
                )?
            };
            return Ok(Route {
                charge_read,
                account_id,
                client,
                pick: None,
                non_metered: false,
                asked: false,
                open: self.source.is_none(),
                own_antigravity: None,
            });
        }
        let mut walk = Walk::begins(service, self.unpressed && !preview);
        let mut own = None;
        let mut own_confirmation = None;
        let mut own_charge_check = None;
        if let Some(source) = &self.source {
            match self.own_account_by_plan(service, db, source, preview, pressed) {
                Ok(()) => {
                    return Ok(Route {
                        charge_read: pressed.read(&source.account_id),
                        account_id: source.account_id.clone(),
                        client: source.client,
                        pick: None,
                        non_metered: true,
                        asked: self.unpressed && !preview,
                        open: false,
                        own_antigravity: (source.client == AccountClient::Antigravity
                            && self.asker == Asker::Person
                            && !preview)
                            .then(|| pressed.antigravity_reading(&source.account_id))
                            .transpose()
                            .map_err(|cause| cause.error(&source.account_id))?,
                    });
                }
                Err(cause) if stands_in_the_way(&cause) => {
                    let carried = match source.client {
                        AccountClient::Codex => true,
                        AccountClient::ClaudeCode | AccountClient::QwenCode => !self.managed,
                        _ => false,
                    };
                    if !carried {
                        return Err(cause);
                    }
                    own_charge_check = cause.details.get(CHARGE_CHECK).cloned();
                    own = no_room_there(&source.account_id, &cause);
                    if let Some(own) = &mut own
                        && own.reason == PROJECT_THRESHOLD
                        && let Err(reserve) = self.own_room(service, db, source, true)
                    {
                        let reserve = no_room_there(&source.account_id, &reserve).ok_or(reserve)?;
                        if reserve.until == own.until {
                            own.reason = reserve.reason;
                        }
                    }
                    if !preview && gate::has_limit_offer(&cause) {
                        own_confirmation = Some((source.client, cause));
                    }
                }
                Err(cause) => return Err(cause),
            }
            excluded.insert(source.account_id.clone());
        } else {
            // A new agent does not keep the account on which this one stands at its limit.
            excluded.extend(self.full.clone());
        }
        let client = self
            .source
            .as_ref()
            .map(|source| source.client)
            .or(self.client);
        if let Some(client) = client {
            let store = db.lock().expect("store poisoned");
            for (id, _) in gate::managed::entries(&self.plan().plan) {
                let account = store.account(id).map_err(store_failure)?;
                if account.is_none_or(|row| row.account.client != client) {
                    excluded.insert(id.into());
                }
            }
        }
        let (kind, review) = active_route(db, &self.role)?;
        let request = self.request(&db.lock().expect("store poisoned"), kind)?;
        // Settings that forbid full access are the reason, and not a lack of room.
        let mut forbidden = None;
        // A form asks nobody, and this question brings no session to another account.
        let asks_token = self.source.is_none() && self.unpressed && !preview;
        let mut token = TokenQuestion::default();
        loop {
            token.within(&walk);
            let pick = match choose_with(
                service,
                db,
                self.plan().clone(),
                request.clone(),
                review.clone(),
                &self.cwd,
                (
                    Scan {
                        excluded: excluded.clone(),
                        refresh: !preview,
                        passive_catalogue: false,
                        own: own.clone(),
                        proven: None,
                        asker: self.asker.clone(),
                        limit_offers: if self.source.is_none() && !preview {
                            self.gates
                        } else if !preview && self.requested_plan_resume {
                            Gates::StrictHandover
                        } else {
                            Gates::Strict
                        },
                        new_agent: false,
                        new_project: false,
                    },
                    self.asked.clone(),
                    Beside {
                        pressed: (!preview).then_some(&mut *pressed),
                        token: asks_token.then_some(&mut token),
                        ..Beside::default()
                    },
                ),
            ) {
                Ok(pick) => pick,
                // The refusal is the reason to ask the client once more.
                Err(_) if token.is_open() => {
                    token.ask(service, &self.cwd)?;
                    continue;
                }
                Err(mut cause) => {
                    if let Some(check) = own_charge_check {
                        cause.details.insert(CHARGE_CHECK.into(), check);
                    } else if self.source.is_some()
                        && let Some(target) = cause
                            .details
                            .get(CHARGE_CHECK)
                            .and_then(|check| check["account_id"].as_str())
                        && !self.carries(service, db, target)?
                    {
                        cause.details.remove(CHARGE_CHECK);
                    }
                    if cause.code == ErrorCode::NoAccount
                        && let Some((client, offer)) = own_confirmation
                    {
                        gate::copy_full_offer(&mut cause, client, &offer);
                    }
                    return Err(forbidden.unwrap_or(cause));
                }
            };
            let id = pick.selected.account_id.clone();
            let named = pick.on_named_plan();
            if !named && walk.over() {
                return Err(forbidden.unwrap_or_else(|| payer_unanswered(&id)));
            }
            if let Some(source) = &self.source {
                let admit = || {
                    let target = self.target(source, &id);
                    if self.requested_plan_resume {
                        service.check_plan_resume_target(&target, false)
                    } else {
                        service.admit_managed_move_target(&target)
                    }
                };
                let admitted = self.carries(service, db, &id)?
                    && (preview
                        || match admit() {
                            Ok(_) => true,
                            Err(cause) if cause.code == ErrorCode::Internal => return Err(cause),
                            Err(cause) => {
                                if cause.code == ErrorCode::Unsupported {
                                    forbidden = Some(cause);
                                }
                                if let Some(own) = &mut own {
                                    own.other_unknown = true;
                                }
                                false
                            }
                        });
                if !admitted {
                    excluded.insert(id);
                    continue;
                }
            }
            // A session that goes to another account has just been admitted there by the same question.
            if self.source.is_none()
                && self.unpressed
                && !preview
                && !named
                && let Err(cause) = check_unpressed(service, db, &pick, &self.cwd)
            {
                if accounts::moves::no_answer(&cause) {
                    forbidden = Some(payer_unanswered(&id));
                } else if !stands_in_the_way(&cause) {
                    return Err(cause);
                }
                excluded.insert(id);
                continue;
            }
            return Ok(Route {
                charge_read: pick.charge_read,
                account_id: id,
                client: pick.selected.tuple.client,
                pick: Some(Arc::new(pick.only())),
                non_metered: true,
                asked: self.unpressed && !preview,
                open: false,
                own_antigravity: None,
            });
        }
    }

    fn request(&self, store: &Store, kind: Kind) -> Result<pick::Request> {
        let source = self
            .source
            .as_ref()
            .map(|source| source.account_id.as_str());
        let client = self.client.unwrap_or(self.role.client);
        let named = self.effort.as_deref();
        let Some(source) = source else {
            let model = self.model.as_deref();
            let effort = asked_effort(&self.role, client, model, named)?;
            let unbound = self.role.session.is_none();
            let asks = Asks {
                client,
                client_chosen: self.client.is_some(),
                model,
                effort,
            };
            return Ok(named_start(&self.role.project_id, kind, unbound, asks));
        };
        let Some(model) = &self.model else {
            return successor(store, &self.role, kind, source);
        };
        let same = client == self.role.client;
        Ok(exact(
            &self.role.project_id,
            kind,
            pick::Tuple {
                client,
                model: model.clone(),
                effort: named
                    .or(self.role.effort.as_deref().filter(|_| same))
                    .and_then(Effort::level),
            },
            source,
        ))
    }
}

/// The session's own account, when it is the lack of room that keeps the session from it.
fn no_room_there(account: &str, cause: &super::super::Failure) -> Option<OwnAccount> {
    let reason = cause.details.get("reason")?.as_str()?;
    matches!(reason, NO_ROOM | "vendor_limit_reached" | PROJECT_THRESHOLD).then(|| OwnAccount {
        id: account.into(),
        reason: reason.into(),
        until: until_of(&cause.details).and_then(|until| parse_limit_timestamp(&until)),
        other_unknown: false,
    })
}

/// The session on one model, whether or not the project's table lists it: the plan picks only the
/// account. The owner's limits on models and effort still count.
fn exact(project: &str, kind: Kind, mut tuple: pick::Tuple, source: &str) -> pick::Request {
    if tuple.effective().is_none() {
        // The effort the picker pins for a model without one.
        tuple.effort = Some(Effort::Medium);
    }
    let request = new_start(project, kind, false);
    pick::Request {
        intent: pick::Intent::Continue(pick::Prior {
            kind,
            risk: if kind == Kind::Critical {
                pick::Risk::High
            } else {
                pick::Risk::Medium
            },
            needs: BTreeSet::new(),
            tuple,
            tier: None,
            account_id: source.into(),
            session_verified: true,
        }),
        // The session's own account is not a candidate here, so it is a move.
        purpose: pick::Purpose::Move,
        ..request
    }
}

/// The same account and model again, for a replacement that the person confirms after reading its
/// pack: what the form showed starts, or nothing does.
pub(in crate::pty::lifecycle) fn again(
    service: &Service,
    db: &SharedStore,
    role: &AdapterRole,
    to: &crate::store::HandoverSide,
    cwd: &Path,
    asked: bool,
) -> Result<Option<Pick>> {
    let Some((account, model)) = to.account_id.as_ref().zip(to.model.as_ref()) else {
        return Ok(None);
    };
    let plan = read(&db.lock().expect("store poisoned"), &role.project_id)?;
    let Some(plan) = plan else {
        return Ok(None);
    };
    let excluded = others(&plan, account);
    let (kind, review) = active_route(db, role)?;
    let asks = Asks {
        client: to.client,
        client_chosen: false,
        model: Some(model.as_str()),
        effort: to.effort.as_deref().and_then(Effort::level),
    };
    let request = named_start(&role.project_id, kind, false, asks);
    let scan = Scan {
        excluded,
        refresh: true,
        passive_catalogue: false,
        own: None,
        proven: None,
        // Only a person replaces an agent so.
        asker: if asked { Asker::Person } else { Asker::Core },
        limit_offers: Gates::Strict,
        new_agent: false,
        new_project: false,
    };
    // The person confirms the same account and model, with a new budget to check that route.
    let mut pressed = super::PressedCharges::default();
    // No client is asked about a stored token here: no agent confirms a replacement.
    choose_with(
        service,
        db,
        plan,
        request,
        review,
        cwd,
        (
            scan,
            None,
            Beside {
                pressed: asked.then_some(&mut pressed),
                ..Beside::default()
            },
        ),
    )
    .map(Some)
}

/// Whether the target home can continue the session in the source home.
pub(super) fn carries_between(
    service: &Service,
    adapter: &crate::claude::Generation,
    id: &str,
    from: &AccountRecord,
    to: &AccountRecord,
) -> bool {
    to.account.client == adapter.binding.client
        && [from, to].into_iter().all(|row| {
            !accounts::plain_home(&row.account) && service.check_codex_move_home(row).is_ok()
        })
        && moves::check_resume_history(service, adapter, to, id).is_ok()
}

/// What a form shows before the press: the person's choice and the account without it. It reads
/// what is stored, asks no vendor and writes nothing.
pub(super) fn preview_launch(
    service: &Service,
    db: &SharedStore,
    args: &crate::wire::accounts::AccountPlanLaunchPreview,
) -> Result<crate::wire::JsonObject> {
    let press = {
        let store = db.lock().expect("store poisoned");
        let role = roles::live_role(&store, &args.role_id)?;
        if role.project_id != args.project_id {
            return Err(super::super::not_found("role", &role.id));
        }
        roles::role_project_record(&store, &role.project_id)?;
        let plan = read(&store, &role.project_id)?.ok_or_else(no_plan)?;
        let mut press = Press::of(service, &store, role, Some(plan))?;
        if args.session == AdapterSessionMode::Resume {
            if !press.goes_on(&store)? {
                return Err(roles::not_resumable("missing_account"));
            }
        } else {
            press.client = args.client;
        }
        press.model.clone_from(&args.model);
        press.keep_client(&store)?;
        press.effort.clone_from(&args.effort);
        press
    };
    let history = (|| {
        let Some((source, history)) = press.source.as_ref().zip(press.codex_history()) else {
            return Ok(None);
        };
        let account = db
            .lock()
            .map_err(|_| super::super::internal())?
            .account(&source.account_id)
            .map_err(store_failure)?
            .ok_or_else(|| super::super::not_found("account", &source.account_id))?;
        Ok(Some((account, history)))
    })();
    let paid_elsewhere = roles::CodexHistory::read_payer(service, history);
    let mut unasked = PressedCharges::default();
    let choice = press.chosen(service, db, true, &mut unasked)?;
    let choice = choice.map(|chosen| {
        let details = chosen.refusal.as_ref().map(|cause| &cause.details);
        json!({
            "account_id": chosen.account_id,
            "client": chosen.client,
            "applies": chosen.applies,
            "reason": chosen.refusal.as_ref().map(reason_of),
            "retry_at": details.and_then(until_of),
        })
    });
    let (mut overloaded, mut slowed, mut skipped) = (None, None, Vec::new());
    let mut charge_check = None;
    let (next, reason, retry_at) =
        match press.by_plan(service, db, true, BTreeSet::new(), &mut unasked) {
            Ok(route) => {
                // Only a model that the person named starts anyway, and then they have to know.
                if press.source.is_none()
                    && let Some(pick) = &route.pick
                {
                    let store = db.lock().expect("store poisoned");
                    overloaded = overloaded_until(&store, &pick.selected.tuple)?;
                }
                let model = route
                    .pick
                    .as_ref()
                    .map(|pick| pick.selected.tuple.model.clone())
                    .or_else(|| press.role.model.clone());
                let transition = if press.source.is_some() {
                    "resume"
                } else {
                    "start"
                };
                let next = json!({
                    "account_id": route.account_id, "client": route.client,
                    "model": model.unwrap_or_default(), "transition": transition,
                });
                (Some(next), None, None)
            }
            Err(cause) if cause.code == ErrorCode::NoAccount || stands_in_the_way(&cause) => {
                slowed = cause.details.get(SLOWED_FROM).cloned();
                skipped = passed_over(&cause);
                charge_check = cause.details.get(CHARGE_CHECK).cloned();
                (None, Some(reason_of(&cause)), until_of(&cause.details))
            }
            Err(cause) => return Err(cause),
        };
    // Said beside an account too: the person may start there and has to know of the pause. An
    // invalid policy is for the press to name.
    let store = db.lock().expect("store poisoned");
    let paused = super::paused(service, &store, &press.role.project_id).unwrap_or(false);
    drop(store);
    let (reason, retry_at) = match overloaded {
        _ if paused => (Some(PAUSED.into()), retry_at),
        Some(until) => (
            Some(OVERLOADED.into()),
            Some(crate::supervisor::timestamp(until)),
        ),
        None => (reason, retry_at),
    };
    let mut answer = crate::ipc::object(json!({
        "outcome": null, "active": null, "limits": [], "skipped": skipped,
        "next": next, "reason": reason, "retry_at": retry_at,
        "auto_move": press.plan().plan.auto_move,
        "choice": choice,
    }));
    answer.extend(slowed.map(|slowed| (SLOWED_FROM.into(), slowed)));
    answer.extend(paid_elsewhere.map(|payer| ("paid_elsewhere".into(), json!(payer))));
    if !paused && let Some(check) = charge_check {
        answer.insert(CHARGE_CHECK.into(), check);
    }
    Ok(answer)
}

/// The accounts that a refusal of the plan weighed, each with the first reason against it.
fn weighed(cause: &super::super::Failure) -> impl Iterator<Item = (&str, &str)> {
    cause
        .details
        .get("candidates")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let reasons = item["reasons"].as_array()?;
            let reason = reasons
                .iter()
                .find(|reason| *reason != EXCLUDED)?
                .as_str()?;
            Some((item["account_id"].as_str()?, reason))
        })
}

/// The same for a form: every account once, though it was weighed with several models.
fn passed_over(cause: &super::super::Failure) -> Vec<serde_json::Value> {
    let mut seen = BTreeSet::new();
    weighed(cause)
        .filter(|(id, _)| seen.insert(*id))
        .map(|(id, reason)| json!({"account_id": id, "reason": reason}))
        .collect()
}

/// The reason that stands in the way, for a refusal of the plan the first of its accounts, always in
/// the words of the plan.
pub(super) fn reason_of(cause: &super::super::Failure) -> String {
    let first = weighed(cause).next().map(|(_, reason)| reason);
    first
        .or_else(|| cause.details.get("reason")?.as_str())
        // A refused move target names its reason per account.
        .or_else(|| cause.details.get("skipped")?["reason"].as_str())
        .map(|reason| match reason {
            "billing_route_unknown" => "billing_unverified",
            reason => reason,
        })
        .or(accounts::moves::no_plan_pays(cause).then_some("billing_unverified"))
        .or((cause.code == ErrorCode::MeteredTarget).then_some("metered"))
        .unwrap_or("unavailable")
        .to_owned()
}

pub(super) fn until_of(details: &crate::wire::JsonObject) -> Option<String> {
    ["until", "retry_at", "resets_at"]
        .into_iter()
        .find_map(|name| details.get(name)?.as_str())
        .map(str::to_owned)
}
