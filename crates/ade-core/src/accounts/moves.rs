//! The admission rule of accounts.md 5.3 for a move by hand, and the
//! evidence a move carries away from the account it leaves.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use ade_platform::Environment;
use serde_json::json;

use super::{
    Result,
    billing_route::{self, AntigravityRefusal, CodexBilling, CodexResumeStore, NoPlan},
    claude_question::{Live, Start, by_answer},
    claude_usage::gets_no_numbers,
    departure::By,
    extra_usage::{chatgpt_sign_in, same_codex_payer},
    gate::Gates,
    get, invalid,
    launch::plain_home,
};
use crate::{
    ipc::{error, internal},
    store::AccountRecord,
    supervisor::{Service, now, recovery_reason::RecoveryEndReason, timestamp},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitReading, AccountOverage, AccountSignIn,
            HomeLocation, HomeState, LimitSource, LimitVerdict, MoveAsked, MoveSkipReason,
            PaidElsewhere, PaidElsewhereKind, Payer, SignInState, parse_limit_timestamp,
        },
        agents::RolePermission,
        common::ErrorCode,
        terminals::SignedOut,
    },
};

/// All that names another payer than the plan for an account: what its settings, those of the project
/// or the environment name, and what its client says of its own sign-in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Payers {
    settings: Option<PaidElsewhere>,
    sign_in: Option<PaidElsewhere>,
}

impl Payers {
    /// By the kind that the person gave the account.
    pub(crate) fn by_kind() -> Self {
        Self {
            settings: None,
            sign_in: Some(PaidElsewhere::by_key()),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.settings.is_none() && self.sign_in.is_none()
    }

    pub(crate) fn has(&self, payer: &PaidElsewhere) -> bool {
        self.settings.as_ref() == Some(payer) || self.sign_in.as_ref() == Some(payer)
    }

    /// What has the person's word as an agent begins on it. A client that names a key beside one of the
    /// settings means that one, so its answer has no word of its own for the time after it.
    pub(crate) fn at_start(mut self) -> Self {
        if self.settings_name_the_sign_in() {
            self.sign_in = None;
        }
        self
    }

    /// Whether the settings name a key or a token. Behind an address or an unreadable file the sign-in
    /// counts for itself.
    fn settings_name_the_sign_in(&self) -> bool {
        use PaidElsewhereKind::{Address, Unreadable};
        (self.settings.as_ref()).is_some_and(|named| !matches!(named.kind, Address | Unreadable))
    }

    /// The one to name first.
    pub(crate) fn first(&self) -> Option<PaidElsewhere> {
        self.settings.clone().or_else(|| self.sign_in.clone())
    }

    /// Drops what is not there any more.
    pub(crate) fn stay_in(&mut self, now: &Self) {
        if self.settings != now.settings {
            self.settings = None;
        }
        if self.sign_in != now.sign_in {
            self.sign_in = None;
        }
    }

    /// Takes over this one of those that are `there`.
    pub(crate) fn take(&mut self, payer: &PaidElsewhere, there: &Self) {
        if there.settings.as_ref() == Some(payer) {
            self.settings.clone_from(&there.settings);
        } else {
            self.sign_in = Some(payer.clone());
        }
    }

    /// What of this is not in `agreed`: of the settings the same kind, by the same file or variable. Of
    /// a key that took the place of another one nothing is seen, since none is read. While the settings
    /// name an agreed key or token, the client that names one means that.
    pub(crate) fn without_a_word(&self, agreed: &Self) -> Self {
        let known = self.settings == agreed.settings;
        let meant = known && self.settings_name_the_sign_in();
        Self {
            settings: self.settings.clone().filter(|_| !known),
            sign_in: (self.sign_in.clone()).filter(|_| !meant && self.sign_in != agreed.sign_in),
        }
    }
}

/// Who pays for the next turn of an agent that goes on where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaysNow {
    Plan,
    /// adehq knows of something else that has a name, so the client was not asked.
    Named,
    /// The client was asked, and something else has a name: `Service::payers` gives it. With a reason
    /// the client has said as well that nobody is signed in to the folder.
    Another(Option<SignedOut>),
    /// Nobody has said who does. With a reason the client has said that nobody is signed in.
    Untold(Option<SignedOut>),
}

/// What became of a sign-in that Claude Code named after one that was over.
enum Renewal {
    /// It is stored, and what is known of the account is of this sign-in from here on.
    Saved,
    /// A sign-in on the plan was stored for the same folder while the question was open.
    AlreadySo,
    /// The account is not the one that was asked about any more.
    Superseded,
}

/// Which end of a sign-in this is, if it is one.
pub(crate) fn signed_out(state: SignInState) -> Option<SignedOut> {
    match state {
        SignInState::SignedOut => Some(SignedOut::Nobody),
        SignInState::Expired => Some(SignedOut::Expired),
        _ => None,
    }
}

#[derive(Clone)]
pub(crate) enum RouteFailure {
    Wait(&'static str),
    GiveUp(RecoveryEndReason),
}

/// The bounds of a move's waits (accounts.md 7).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Policy {
    /// `move_turn_wait_ms`: how long `waiting_turn_end` waits.
    pub(crate) turn_wait: Duration,
    /// `move_confirm_ms`: how long `verifying` waits for the adapter.
    pub(crate) confirm: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            turn_wait: Duration::from_millis(600_000),
            confirm: Duration::from_millis(120_000),
        }
    }
}

/// What the admission rule needs to know about the move it admits.
pub(crate) struct TargetRequest<'a> {
    pub(crate) role_key: &'a str,
    pub(crate) source: &'a str,
    pub(crate) target: &'a str,
    pub(crate) client: AccountClient,
    /// The tab's working directory, where the sign-in is checked.
    pub(crate) cwd: &'a Path,
    pub(crate) project: Option<&'a str>,
    pub(crate) confirm_spend: bool,
    pub(crate) billing: Option<BillingCheck<'a>>,
    /// What the launch on the target will ask for, a request's own profile included.
    pub(crate) permission: RolePermission,
    /// The person chose this account in this action, so an account the role left on a limit opens
    /// on a reading of it taken now (check 2).
    pub(crate) by_hand: bool,
    /// An agent asked for this start.
    pub(crate) by_agent: bool,
}

/// What a check of the target asks of its client.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asks {
    /// The sign-in, and a new reading.
    All,
    /// The sign-in, and a reading only where the stored one says nothing.
    SignIn,
    /// Nothing, since the agent has been stopped: what the client said before that counts.
    Nothing,
}

#[derive(Clone, Copy)]
pub(crate) struct BillingCheck<'a> {
    pub(crate) env: &'a Environment,
    pub(crate) codex_openai_thread: bool,
}

/// A move from or to an account whose history ADE does not keep in its shared store
/// (accounts.md 5.5), refused from one place for the source and the target.
fn plain_refusal() -> crate::wire::common::Error<ErrorCode> {
    error(
        ErrorCode::MoveNotSupported,
        "This session cannot be moved now",
        false,
        json!({"reason": "plain_home"}),
    )
}

/// Why a route is given up for an account whose client gives no numbers.
const NO_NUMBERS: &str = "reading_unknown";

const CLAUDE_PLAN_METHOD: &str = "claude.ai";

/// In the details of a skip: the client on the account did not answer in time.
const UNANSWERED: &str = "unanswered";
/// The client was asked for its status alone, and no later step for the account asks at all: whether
/// it said nothing.
const ASKED_ALONE: &str = "asked_alone";

/// What `Service::route` found, as the reason for which a move leaves the account out.
fn left_out(row: &AccountRecord, cause: RouteFailure) -> crate::wire::common::Error<ErrorCode> {
    let reason = match cause {
        RouteFailure::GiveUp(RecoveryEndReason::Home) => MoveSkipReason::Home,
        RouteFailure::GiveUp(RecoveryEndReason::SignIn) => MoveSkipReason::SignedOut,
        RouteFailure::GiveUp(RecoveryEndReason::Metered) => MoveSkipReason::Metered,
        RouteFailure::GiveUp(RecoveryEndReason::BillingRoute) => {
            MoveSkipReason::BillingRouteUnknown
        }
        _ => MoveSkipReason::ReadingUnknown,
    };
    let mut refusal = skipped(&row.account.id, reason);
    if matches!(cause, RouteFailure::Wait(_)) {
        refusal.details.insert(UNANSWERED.into(), json!(true));
    }
    refusal
}

/// Whether this refusal says only that the client did not answer.
pub(crate) fn no_answer(refusal: &crate::wire::common::Error<ErrorCode>) -> bool {
    refusal.details.contains_key(UNANSWERED)
}

/// Where the next step for this account would ask nobody and go by what is stored, although its
/// client has just been asked: whether that one said nothing.
pub(crate) fn asked_alone(refusal: &crate::wire::common::Error<ErrorCode>) -> Option<bool> {
    refusal.details.get(ASKED_ALONE)?.as_bool()
}

/// Whether an account was left out only because its client did not answer.
pub(crate) fn unanswered(
    store: &crate::store::Store,
    skip: &crate::wire::accounts::AccountMoveSkip,
    refusal: Option<&crate::wire::common::Error<ErrorCode>>,
) -> Result<bool> {
    use crate::wire::usage::UsageNoneWhy;
    if skip.reason != MoveSkipReason::ReadingUnknown {
        return Ok(false);
    }
    if refusal.is_some_and(no_answer) {
        return Ok(true);
    }
    let account = store
        .account(&skip.account_id)
        .map_err(super::store_error)?;
    Ok(account.is_some_and(|account| {
        matches!(
            account.limit_failure,
            Some((UsageNoneWhy::ClaudeNoAnswer, _))
        )
    }))
}

pub(crate) fn skipped(
    account: &str,
    reason: MoveSkipReason,
) -> crate::wire::common::Error<ErrorCode> {
    error(
        ErrorCode::NoMoveTarget,
        "The target account cannot take this session now",
        true,
        json!({"skipped": {"account_id": account, "reason": reason}}),
    )
}

/// In the details of a metered target: no plan pays there at all.
const NO_PLAN: &str = "no_plan";

/// Whether the target was refused since a key pays there, and not for a plan's extra charges.
pub(crate) fn no_plan_pays(refusal: &crate::wire::common::Error<ErrorCode>) -> bool {
    refusal.code == ErrorCode::MeteredTarget && refusal.details.contains_key(NO_PLAN)
}

/// The refusal of a target by what is stored of it.
fn metered(row: &AccountRecord, confirm_spend: bool) -> crate::wire::common::Error<ErrorCode> {
    let refusal = may_spend(&row.account.id, confirm_spend);
    if row.account.has_no_plan() {
        by_key(refusal)
    } else {
        refusal
    }
}

fn by_key(
    mut refusal: crate::wire::common::Error<ErrorCode>,
) -> crate::wire::common::Error<ErrorCode> {
    refusal.details.insert(NO_PLAN.into(), json!(true));
    refusal
}

/// Before S4 enforces a project cap, no cap exists and none is enforced
/// (accounts.md 5.1), so `enforced_cap` is always missing.
fn may_spend(account: &str, confirm_spend: bool) -> crate::wire::common::Error<ErrorCode> {
    let mut missing = vec!["enforced_cap"];
    if !confirm_spend {
        missing.push("confirm_spend");
    }
    error(
        ErrorCode::MeteredTarget,
        "The target account may spend money",
        false,
        json!({"account_id": account, "missing": missing}),
    )
}

/// Which account a start is checked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Whose {
    Any,
    /// The one that the agent works on already. The token of a subscription that stands in the
    /// settings pays for it there as before, while no agent is brought to an account with one: adehq
    /// cannot tell whose plan it is.
    AgentsOwn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChargeRule {
    RequireNonMetered,
    DeferToContinueGate,
}

/// The live check needed before recovering an agent's own session on this account.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnRecoveryRoute {
    Again,
    AfterOtherReset,
    ByTime,
}

/// Whether the client names a token. It gives the same name to a sign-in of the Console without a
/// key, which is billed by use, so the name alone does not say that a subscription pays
/// (`Service::token_in_settings`).
fn names_a_token(row: &AccountRecord, live: &AccountSignIn) -> bool {
    row.account.client == AccountClient::ClaudeCode
        && live.state == SignInState::SignedIn
        && live.method.as_deref() == Some("oauth_token")
}

/// The owner's word on the account, and the client's: ADE does not know the cost of one that the
/// plan may not choose by itself or what is left, whatever kind the account was stored with.
fn non_metered(row: &AccountRecord) -> bool {
    !row.may_charge(now()) && row.account.client.definition().capabilities.plan_may_choose
}

/// The refusal of a move's target that is not a subscription without
/// overage, for the check that runs where the spawn is committed.
pub(crate) fn metered_refusal(
    row: &AccountRecord,
) -> Option<crate::wire::common::Error<ErrorCode>> {
    (!non_metered(row)).then(|| metered(row, false))
}

/// A subscription of which nobody can say yet whether it charges extra. One that is known to is
/// used only where somebody names it (accounts.md 3.4).
pub(crate) fn unchecked(row: &AccountRecord) -> bool {
    !non_metered(row)
        && row.account.kind == AccountKind::Subscription
        && row.account.overage != AccountOverage::Possible
        && row.account.payer() != Payer::Key
}

impl Service {
    pub(crate) fn move_billing_verified(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> bool {
        non_metered(row) && self.move_billing_route_verified(row, cwd, billing)
    }

    fn move_billing_route_verified(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> bool {
        let codex = CodexBilling::Move {
            openai: billing.codex_openai_thread,
        };
        self.route_shown(row, cwd, &mut billing.env.clone(), codex, Whose::Any)
            .is_ok()
    }

    /// Whether the token of a subscription pays there: it stands in the settings, and nothing beside
    /// it names another payer.
    pub(crate) fn pays_by_token(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> bool {
        matches!(row.account.payer(), Payer::Token | Payer::Plan)
            && non_metered(row)
            && self.token_in_settings(row, cwd, billing.env)
    }

    /// Whether the settings that count in this folder name the token of a subscription and no other
    /// payer. A launch takes it out of the environment, so the client has it from nowhere else. Only
    /// that it is named is read, never its value.
    fn token_in_settings(&self, row: &AccountRecord, cwd: &Path, env: &Environment) -> bool {
        row.account.client == AccountClient::ClaudeCode
            && self.account_home(row).is_some_and(|home| {
                super::billing_route::claude_names_only_a_token(self, &home, cwd, env)
            })
    }

    /// Whether Claude Code signs in with a token there, by what it said last or by what is stored.
    pub(crate) fn signed_in_by_token(&self, row: &AccountRecord) -> bool {
        match self.accounts.proofs.denied(row) {
            Some(live) => names_a_token(row, &live),
            None => {
                row.account.payer() == Payer::Token && !self.accounts.proofs.names_the_plan(row)
            }
        }
    }

    /// Whether the plan pays for no work there whatever the client says: by the kind of the account, or
    /// by its settings, those of the project or the environment.
    pub(crate) fn has_another_payer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
    ) -> bool {
        row.account.has_no_plan() || self.named_in_settings(row, cwd, env).is_some()
    }

    /// What the settings of the account, those of the project or the environment name in place of the
    /// plan, whatever the client says.
    pub(crate) fn named_in_settings(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
    ) -> Option<PaidElsewhere> {
        let env = &mut env.clone();
        match self.route_shown(row, cwd, env, CodexBilling::New, Whose::AgentsOwn) {
            Err(NoPlan::Named(named, _)) => Some(named),
            _ => None,
        }
    }

    /// The same, and beside it what the client said last of its own sign-in. Neither hides the other.
    pub(crate) fn payers(&self, row: &AccountRecord, cwd: &Path, env: &Environment) -> Payers {
        // Not `has_no_plan`, which is true as well where only the client names a key.
        if row.account.kind != AccountKind::Subscription {
            return Payers::by_kind();
        }
        // A stored key stays strict: a plan that is known only by its numbers does not lift it, so it
        // counts here without a look at `names_the_plan`, which the token below has.
        let key = self.accounts.proofs.names_a_key(row) || row.account.payer() == Payer::Key;
        let token = || {
            row.account.client != AccountClient::Codex
                && self.signed_in_by_token(row)
                && !self.token_in_settings(row, cwd, env)
        };
        Payers {
            settings: self.named_in_settings(row, cwd, env),
            sign_in: if key {
                Some(PaidElsewhere::by_key())
            } else {
                token().then(PaidElsewhere::unnamed)
            },
        }
    }

    /// What the account, its settings, those of the project and the environment name in place of the
    /// plan, for a session that goes on under the account it is on. No client is asked.
    pub(crate) fn paid_elsewhere(
        &self,
        row: &AccountRecord,
        session: Option<&str>,
        cwd: &Path,
        env: &Environment,
    ) -> Option<PaidElsewhere> {
        if let Some(named) = self.other_payer_from_settings(row, cwd, env) {
            return Some(named);
        }
        if row.account.client != AccountClient::Codex {
            let unknown = self.signed_in_by_token(row) && !self.token_in_settings(row, cwd, env);
            return unknown.then(PaidElsewhere::unnamed);
        }
        let id = session?;
        let home = self.account_home(row)?;
        let Ok(store) = self.codex_resume_store(row, true) else {
            return Some(PaidElsewhere::unnamed());
        };
        let provider =
            super::billing_route::resume_codex_provider(self, &home, cwd, env, (id, store));
        match (store, provider) {
            (_, Ok(Some(false)) | Err(_)) | (CodexResumeStore::Adopted, Ok(None)) => {
                Some(PaidElsewhere::unnamed())
            }
            _ => None,
        }
    }

    /// A saved Codex conversation's payer for preview, limit offers and a person's
    /// paused replacement. The thread read may wait briefly on SQLite.
    pub(crate) fn codex_conversation_payer(
        &self,
        row: &AccountRecord,
        id: &str,
        cwd: &Path,
        env: &Environment,
    ) -> Option<PaidElsewhere> {
        if let Some(named) = self.other_payer_from_settings(row, cwd, env) {
            return Some(named);
        }
        let Some(home) = self.account_home(row) else {
            return Some(PaidElsewhere::unnamed());
        };
        let Ok(store) = self.codex_resume_store(row, true) else {
            return Some(PaidElsewhere::unnamed());
        };
        let provider =
            super::billing_route::conversation_codex_provider(self, &home, cwd, env, (id, store));
        match (store, provider) {
            (_, Ok(Some(false)) | Err(_)) | (CodexResumeStore::Adopted, Ok(None)) => {
                Some(PaidElsewhere::unnamed())
            }
            _ => None,
        }
    }

    fn other_payer_from_settings(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
    ) -> Option<PaidElsewhere> {
        if row.account.has_no_plan() || self.accounts.proofs.names_a_key(row) {
            return Some(PaidElsewhere::by_key());
        }
        self.named_in_settings(row, cwd, env)
    }

    pub(crate) fn prepare_plan_billing(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &mut Environment,
        codex: CodexBilling<'_>,
        own: bool,
    ) -> bool {
        let whose = if own { Whose::AgentsOwn } else { Whose::Any };
        self.prepare_billing(row, cwd, env, codex, whose)
    }

    /// Pin the payer of an idle window retry whose gates require fresh room.
    pub(crate) fn prepare_window_retry_billing(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &mut Environment,
        codex: CodexBilling<'_>,
    ) -> bool {
        !row.account.has_no_plan()
            && !self.accounts.proofs.names_a_key(row)
            && self
                .route_shown(row, cwd, env, codex, Whose::AgentsOwn)
                .is_ok()
    }

    pub(crate) fn codex_resume_billing<'a>(
        &self,
        row: &AccountRecord,
        id: &'a str,
        own: bool,
    ) -> Result<CodexBilling<'a>> {
        let store = self.codex_resume_store(row, own)?;
        Ok(CodexBilling::Resume { id, store })
    }

    fn codex_resume_store(&self, row: &AccountRecord, own: bool) -> Result<CodexResumeStore> {
        let store = if self.codex_store_assigned(row)? {
            CodexResumeStore::Assigned
        } else if own && super::plain_home(&row.account) {
            CodexResumeStore::Adopted
        } else {
            CodexResumeStore::Legacy
        };
        Ok(store)
    }

    fn prepare_billing(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &mut Environment,
        codex: CodexBilling<'_>,
        whose: Whose,
    ) -> bool {
        non_metered(row) && self.route_shown(row, cwd, env, codex, whose).is_ok()
    }

    fn route_shown(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &mut Environment,
        codex: CodexBilling<'_>,
        whose: Whose,
    ) -> std::result::Result<(), NoPlan> {
        if row.account.client == AccountClient::Antigravity {
            return super::billing_route::antigravity_can_prove_at_start(self, row, env)
                .then_some(())
                .ok_or(NoPlan::Unproven);
        }
        let home = self.account_home(row).ok_or(NoPlan::Unproven)?;
        super::billing_route::prepare(self, row.account.client, &home, cwd, env, codex, whose)
    }

    /// The launch applies the shared SQLite directory only for enrolled, intact Codex homes.
    pub(crate) fn check_codex_move_home(&self, row: &AccountRecord) -> Result<()> {
        if row.account.client == AccountClient::Codex
            && (self.codex_sqlite(row)?.is_none()
                || !super::billing_route::codex_uses_shared_store(self, row.canonical.as_path()))
        {
            return Err(plain_refusal());
        }
        Ok(())
    }

    /// The owner's target against the four checks of accounts.md 5.3, then the
    /// gates of 4.4. Check 4 comes before check 3, so a metered target says so
    /// whatever its reading. The returned row is the target as it stood after
    /// its limits were read.
    pub(crate) fn admit_move_target(&self, request: &TargetRequest<'_>) -> Result<AccountRecord> {
        self.check_move_target(request, Asks::All, false)
    }

    /// The same between the stop and the start on the target, where nobody waits for a client.
    pub(crate) fn recheck_move_target(&self, request: &TargetRequest<'_>) -> Result<AccountRecord> {
        self.check_move_target(request, Asks::Nothing, false)
    }

    /// The managed evaluator has already checked current room and may have
    /// refreshed the reading. Keep valid report evidence on platforms where a
    /// standalone probe cannot run, and read again if that evidence went stale.
    pub(crate) fn admit_managed_move_target(
        &self,
        request: &TargetRequest<'_>,
    ) -> Result<AccountRecord> {
        self.check_move_target(request, Asks::SignIn, false)
    }

    /// A person asked to resume by the plan. Its target must still show room after a stop.
    pub(crate) fn check_plan_resume_target(
        &self,
        request: &TargetRequest<'_>,
        recheck: bool,
    ) -> Result<AccountRecord> {
        let asks = if recheck { Asks::Nothing } else { Asks::SignIn };
        self.check_move_target(request, asks, true)
    }

    fn check_move_target(
        &self,
        request: &TargetRequest<'_>,
        asks: Asks,
        requested_plan_resume: bool,
    ) -> Result<AccountRecord> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let id = request.target;
        let (mut row, source, departure) = {
            let store = handle.lock().expect("store poisoned");
            let row = get(&store, id)?;
            super::gate::refuse_held(&store, id)?;
            let departure = store
                .departure(request.role_key, id)
                .map_err(super::store_error)?;
            // Only a client with plain homes needs the source's record, and only for that.
            let source = (request.client != AccountClient::ClaudeCode)
                .then(|| get(&store, request.source).ok())
                .flatten();
            (row, source, departure)
        };
        if row.account.client != request.client {
            return Err(invalid("/args/to_account_id", "client_mismatch"));
        }
        if id == request.source {
            return Err(invalid("/args/to_account_id", "same_account"));
        }
        self.require_start_key(&row)?;
        self.check_account_home(&row)
            .map_err(|_| skipped(id, MoveSkipReason::Home))?;
        if let Some(source) = &source {
            self.require_account_home(source)?;
        }
        if plain_home(&row.account)
            || source
                .as_ref()
                .is_some_and(|source| plain_home(&source.account))
        {
            return Err(plain_refusal());
        }
        if request.client == AccountClient::Codex {
            self.check_codex_move_home(&row)?;
            if let Some(source) = &source {
                self.check_codex_move_home(source)?;
            }
            if !self.codex_hook_approved(&row, || self.codex_takes_launch_hooks())
                // An automatic move would stop at Codex's question with nobody to answer it.
                || (request.billing.is_some() && self.codex_needs_person(&row))
            {
                return Err(error(
                    ErrorCode::MoveNotSupported,
                    "Codex has not approved ADE's hooks on the target account. Start an agent there and trust them, then retry.",
                    false,
                    json!({"reason": "codex_trust_pending"}),
                ));
            }
        }
        if let Some(home) = self.account_home(&row) {
            let env = self
                .platform
                .shells
                .base_environment(false)
                .map_err(|_| internal())?
                .env;
            crate::agents::role_profile::check_permission(
                request.client,
                request.permission,
                &home,
                request.cwd,
                &env,
            )?;
        }
        // 1. A live account whose home and stored sign-in can start a session.
        let view = self.account_view(row.clone());
        if view.home.state != HomeState::Ok {
            return Err(skipped(id, MoveSkipReason::Home));
        }
        if matches!(
            view.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        ) {
            return Err(skipped(id, MoveSkipReason::SignedOut));
        }
        // 2. A departure holds until its window resets, or until the account's own reading proves
        // that it was reset early (`reset_early`). One without an end
        // holds until a later reading shows room, which check 3 asks for; for Qwen Code, which
        // has no reading to show room, until a successful subscription turn on the account
        // ends it (`apply_qwen_effect`), and a sign-in change does not.
        match departure {
            Some(Some(until)) if until > now() => {
                // The person's move asks now. adehq's own goes by what was read anyway.
                let asked_at = now();
                let asks_now = request.by_hand && asks != Asks::Nothing;
                if asks_now {
                    let _ = self.read_limits_for_start(id);
                }
                // The press that asked goes by the answer to it: one that was read no earlier
                // than a reading interval before.
                let client = row.account.client.definition();
                let since = (asks_now && client.capabilities.limit_probe.is_some())
                    .then(|| asked_at.saturating_sub(self.accounts.limits.min_interval_ms));
                let by = if request.by_hand {
                    By::Hand { since }
                } else {
                    By::Itself {
                        project: request.project,
                    }
                };
                let store = handle.lock().expect("store poisoned");
                let early = self.reset_early(&store, request.role_key, id, by);
                if !early.map_err(super::store_error)? {
                    let mut refusal = skipped(id, MoveSkipReason::LeftOnLimit);
                    refusal.details["skipped"]["until"] = json!(timestamp(until));
                    // Only a person's move asked, so only its refusal says what came of it.
                    if let Some(since) = since {
                        let full = self.answered_full(&store, id, since);
                        let asked = if full.map_err(super::store_error)? {
                            MoveAsked::NoRoom
                        } else {
                            MoveAsked::NoAnswer
                        };
                        refusal.details["skipped"]["asked"] = json!(asked);
                    }
                    return Err(refusal);
                }
            }
            Some(None) if request.client == AccountClient::QwenCode => {
                return Err(skipped(id, MoveSkipReason::LeftOnLimit));
            }
            _ => {}
        }
        // On a Codex subscription with unknown charges, a live answer can identify a
        // sign-in problem that the person needs to fix before checking charges.
        let codex_sign_in_first = asks != Asks::Nothing
            && request.client == AccountClient::Codex
            && row.account.sign_in.state == SignInState::SignedIn
            && !row.account.has_no_plan()
            && row.account.overage == AccountOverage::Unknown;
        if !codex_sign_in_first
            && asks != Asks::Nothing
            && !request.by_hand
            && (request.client != AccountClient::ClaudeCode || !non_metered(&row))
            && self.extra_charges_need_reading(&row)
        {
            let _ = self.read_limits_for_start(id);
            row = get(&handle.lock().expect("store poisoned"), id)?;
        }
        // A key heard before the stop is the billing route, even if it broke the charge scope.
        if request.client == AccountClient::Codex
            && asks == Asks::Nothing
            && self.accounts.proofs.names_a_key(&row)
        {
            return Err(by_key(may_spend(id, request.confirm_spend)));
        }
        // 4. The target has a subscription with no extra charges and a plan sign-in now.
        if !non_metered(&row) && !codex_sign_in_first {
            return Err(metered(&row, request.confirm_spend));
        }
        if let Some(billing) = request.billing {
            if row.account.client == AccountClient::Antigravity {
                let budget = (asks != Asks::Nothing).then_some(self.accounts.vendor_timeout);
                self.antigravity_move_route(&row, billing.env, budget)
                    .map_err(|cause| left_out(&row, cause))?;
            } else {
                let verified = if codex_sign_in_first {
                    self.move_billing_route_verified(&row, request.cwd, billing)
                } else {
                    self.move_billing_verified(&row, request.cwd, billing)
                };
                if !verified {
                    return Err(skipped(id, MoveSkipReason::BillingRouteUnknown));
                }
            }
        }
        // Nobody is asked between the stop and the start, so what the client named last counts.
        if request.client != AccountClient::Codex
            && asks == Asks::Nothing
            && self.accounts.proofs.names_a_key(&row)
        {
            return Err(by_key(may_spend(id, request.confirm_spend)));
        }
        // Qwen Code has no status command to ask (accounts.md 5.3): check 1 has read its stored
        // sign-in, and no program of it runs here.
        if asks != Asks::Nothing && request.client == AccountClient::ClaudeCode {
            // Nobody can renew the numbers there, and without room in them no move goes on.
            if !request.by_hand && gets_no_numbers(&row) {
                match self.target_verdict(&row) {
                    LimitVerdict::Room => {}
                    LimitVerdict::Full => return Err(skipped(id, MoveSkipReason::ReadingFull)),
                    LimitVerdict::Unknown => {
                        return Err(skipped(id, MoveSkipReason::ReadingUnknown));
                    }
                }
            }
            let start = if request.billing.is_some() {
                Start::Automatic
            } else {
                Start::ByHand
            };
            let alone = asks == Asks::SignIn && start == Start::ByHand && gets_no_numbers(&row);
            let said = |mut refusal: crate::wire::common::Error<ErrorCode>| {
                if alone {
                    refusal.details.insert(ASKED_ALONE.into(), json!(false));
                }
                Err(refusal)
            };
            match self.live_claude_sign_in(&row, request.cwd, start, None)? {
                Live::SignIn(live)
                    if live.state == SignInState::SignedIn
                        && live.method.as_deref() == Some("claude.ai") => {}
                // A plan pays, and adehq cannot tell whose.
                Live::SignIn(live) if live.method.as_deref() == Some("oauth_token") => {
                    return said(skipped(id, MoveSkipReason::BillingRouteUnknown));
                }
                Live::SignIn(live) if live.state != SignInState::SignedIn => {
                    return said(skipped(id, MoveSkipReason::SignedOut));
                }
                Live::SignIn(_) => return said(by_key(may_spend(id, request.confirm_spend))),
                Live::Nobody(_) => return said(skipped(id, MoveSkipReason::SignedOut)),
                Live::NoNumbers => return Err(skipped(id, MoveSkipReason::ReadingUnknown)),
                live @ (Live::NoAnswer | Live::Silent) => {
                    let row = get(&handle.lock().expect("store poisoned"), id)?;
                    let marked = start == Start::Automatic || request.by_agent;
                    let (mut refusal, unread) = self.silent_target(&row, marked);
                    let alone = asks == Asks::SignIn && matches!(live, Live::Silent);
                    if unread && !marked && alone {
                        refusal.details.insert(ASKED_ALONE.into(), json!(true));
                    }
                    return Err(refusal);
                }
            }
        }
        if asks != Asks::Nothing && request.client == AccountClient::Codex {
            let refusal = may_spend(id, request.confirm_spend);
            match self.live_codex_sign_in(&row, request.cwd, false, None)? {
                Some(live) if live.state == SignInState::SignedIn => match live.method.as_deref() {
                    Some("chatgpt") => {}
                    Some(_) => return Err(by_key(refusal)),
                    None => return Err(refusal),
                },
                // Another provider works there, so no plan of OpenAI pays.
                Some(live) if live.state == SignInState::Unknown => return Err(refusal),
                Some(_) => return Err(skipped(id, MoveSkipReason::SignedOut)),
                None if codex_sign_in_first => return Err(metered(&row, request.confirm_spend)),
                // A person's own press keeps its word.
                None if request.by_hand => return Err(refusal),
                None => {
                    let row = get(&handle.lock().expect("store poisoned"), id)?;
                    return Err(self.silent_target(&row, true).0);
                }
            }
        }
        // 3. A reading taken now, fresh for a move (accounts.md 4.2, 4.3).
        if asks == Asks::All
            || codex_sign_in_first && self.extra_charges_need_reading(&row)
            || asks == Asks::SignIn && self.target_verdict(&row) == LimitVerdict::Unknown
        {
            let _ = self.read_account_limits(id);
        }
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        // The owner can edit the account while its limits are read, and the
        // row after the reading is the one the move goes by.
        if !non_metered(&row) {
            return Err(metered(&row, request.confirm_spend));
        }
        let verdict = if request.billing.is_some()
            && request.client == AccountClient::QwenCode
            && row
                .account
                .limits
                .as_ref()
                .is_none_or(|reading| reading.source != LimitSource::QwenQuotaError)
        {
            LimitVerdict::Unknown
        } else {
            self.target_verdict(&row)
        };
        match verdict {
            LimitVerdict::Room => {}
            LimitVerdict::Full => return Err(skipped(id, MoveSkipReason::ReadingFull)),
            LimitVerdict::Unknown if asks == Asks::Nothing => {}
            LimitVerdict::Unknown => return Err(skipped(id, MoveSkipReason::ReadingUnknown)),
        }
        // The owner's ceiling and the project's share, with one fresh read
        // for an unknown gate, as a start has (accounts.md 4.4).
        if asks == Asks::Nothing {
            self.plan_start_gates(id, request.project)?;
            if requested_plan_resume {
                let store = handle.lock().expect("store poisoned");
                let row = get(&store, id)?;
                if let Some(refusal) = super::gate::asked_refusal(
                    self,
                    &store,
                    &row,
                    request.project,
                    now(),
                    Gates::StrictHandover,
                )
                .map_err(super::store_error)?
                {
                    return Err(refusal);
                }
            }
        } else {
            let gates = if request.by_hand || requested_plan_resume {
                Gates::StrictHandover
            } else {
                Gates::Strict
            };
            self.check_start_gates(id, request.project, gates)?;
        }
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        if !non_metered(&row) {
            return Err(metered(&row, request.confirm_spend));
        }
        Ok(row)
    }

    /// Where the client looks for a session's history under this account: its
    /// own home, or the client's default one (accounts.md 5.5).
    pub(crate) fn account_home(&self, row: &AccountRecord) -> Option<PathBuf> {
        self.require_account_home(row).ok()?;
        if row.account.home.location == HomeLocation::ClientDefault {
            let client = row.account.client;
            Some(self.platform.paths.home().join(client.plain_home()))
        } else {
            row.account
                .home
                .canonical_path
                .as_deref()
                .map(PathBuf::from)
        }
    }

    /// The verdict of a target's stored reading for a move. Qwen Code exposes no reading, so for
    /// a move by hand a target with none is `room` (the lead's accepted exception, accounts.md
    /// 4.2 and 5.3), and one with its quota error is `full` until a successful turn clears the
    /// reading or a reset time the reading names has passed. Every other client's missing
    /// reading is `unknown`.
    pub(crate) fn target_verdict(&self, row: &AccountRecord) -> LimitVerdict {
        if row.account.client == AccountClient::QwenCode {
            match &row.account.limits {
                None => return LimitVerdict::Room,
                // Whatever its age: the 402 stands until a later session succeeds on the account.
                Some(reading) if reading.source == LimitSource::QwenQuotaError => {
                    let passed = reading.windows.iter().any(|window| {
                        window
                            .resets_at
                            .as_deref()
                            .and_then(parse_limit_timestamp)
                            .is_some_and(|reset| reset < now())
                    });
                    return if passed {
                        LimitVerdict::Room
                    } else {
                        LimitVerdict::Full
                    };
                }
                Some(_) => {}
            }
        }
        self.move_verdict(row.account.limits.clone())
    }

    /// Recovery's verdict (recovery.md, account eligibility): only a current
    /// reading that shows room authorizes an unattended launch. Qwen Code has
    /// no reading that shows room, so its missing reading stays unknown, a
    /// quota error is full until its reset, and a past reset proves nothing.
    pub(crate) fn recovery_verdict(&self, row: &AccountRecord) -> LimitVerdict {
        if row.account.client == AccountClient::QwenCode {
            return match &row.account.limits {
                Some(reading) if reading.source == LimitSource::QwenQuotaError => {
                    let pending = reading.windows.iter().any(|window| {
                        window
                            .resets_at
                            .as_deref()
                            .and_then(parse_limit_timestamp)
                            .is_some_and(|reset| reset > now())
                    });
                    if pending {
                        LimitVerdict::Full
                    } else {
                        LimitVerdict::Unknown
                    }
                }
                _ => LimitVerdict::Unknown,
            };
        }
        self.move_verdict(row.account.limits.clone())
    }

    /// Whether the account's own session may go on there, or its line start a turn: by the start
    /// bound, since work already started goes on (pick.md, "The two bounds of room"). Another
    /// account for a session goes by `recovery_verdict`.
    pub(crate) fn start_verdict(&self, row: &AccountRecord) -> LimitVerdict {
        self.start_verdict_at(row, now())
    }

    pub(crate) fn start_verdict_at(&self, row: &AccountRecord, at: i64) -> LimitVerdict {
        if row.account.client == AccountClient::QwenCode {
            return self.recovery_verdict(row);
        }
        self.accounts.limits.start_verdict_at(
            row.account.limits.as_ref(),
            at,
            row.vendor_off(at).is_some(),
        )
    }

    pub(crate) fn start_closed_until(&self, row: &AccountRecord, at: i64) -> Option<i64> {
        self.accounts
            .limits
            .closed_until(row.account.limits.as_ref()?, row.vendor_off(at).is_some())
    }

    /// `recovery_route` for a new session on another account that nobody pressed for (accounts.md
    /// 5.3): the client is asked as for a move, whatever it said before, and one that has just been
    /// asked and ends soon is waited for. With the reason for which a move leaves that account out.
    pub(crate) fn check_new_session(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> Result<()> {
        self.route_for(
            row,
            cwd,
            billing.env,
            Start::Automatic,
            Whose::Any,
            CodexBilling::New,
        )
        .map_err(|cause| left_out(row, cause))
    }

    /// The same where the room is judged elsewhere, and only who pays is asked. The question about the
    /// limits goes first here too; a folder that gets none is asked who is signed in beside a client
    /// that is only introduced (accounts.md 1.5, rule 3).
    pub(crate) fn check_payer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> Result<()> {
        self.payer_checked(row, cwd, billing, Whose::Any)
    }

    /// `check_payer` for a session that goes on under the account it is on, where the token of a
    /// subscription pays too.
    pub(crate) fn check_own_payer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> Result<()> {
        self.payer_checked(row, cwd, billing, Whose::AgentsOwn)
    }

    /// The live Claude subscription method, before reading limits for a person's press.
    /// The boolean is false for a subscription token verified in settings.
    pub(crate) fn check_pressed_own_claude_payer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        until: Instant,
    ) -> std::result::Result<(AccountSignIn, bool), RouteFailure> {
        let unverified = || RouteFailure::GiveUp(RecoveryEndReason::BillingRoute);
        let whose = Whose::AgentsOwn;
        if row.account.has_no_plan() {
            return Err(unverified());
        }
        self.route_shown(row, cwd, &mut env.clone(), CodexBilling::New, whose)
            .map_err(|_| unverified())?;
        let live = self
            .claude_status_for_press(row, cwd, until)
            .map_err(|()| unverified())?
            .ok_or(RouteFailure::Wait("sign_in_check"))?;
        self.payer_from_sign_in(
            row,
            cwd,
            env,
            whose,
            ChargeRule::DeferToContinueGate,
            (&live, CLAUDE_PLAN_METHOD),
        )
        .map(|plan| (live, plan))
    }

    /// Check the static route without pre-judging the charge question on this press.
    pub(crate) fn pressed_codex_billing_verified(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
    ) -> bool {
        let mut route = row.clone();
        route.account.overage = AccountOverage::None;
        let billing = BillingCheck {
            env,
            codex_openai_thread: true,
        };
        self.move_billing_verified(&route, cwd, billing)
    }

    /// Prove the Codex payer before the gate checks charges. The result says whether the payer
    /// was already the saved one when the question began, even if the answer just replaced it.
    pub(crate) fn check_pressed_own_codex_payer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        until: Instant,
    ) -> std::result::Result<bool, RouteFailure> {
        if !self.pressed_codex_billing_verified(row, cwd, env) {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::BillingRoute));
        }
        let live = self
            .live_codex_sign_in(row, cwd, false, Some(until))
            .map_err(|_| RouteFailure::Wait("sign_in_check"))?
            .ok_or(RouteFailure::Wait("sign_in_check"))?;
        if live.state == SignInState::Unknown {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::BillingRoute));
        }
        let same = same_codex_payer(&row.account.sign_in, &live);
        self.payer_from_sign_in(
            row,
            cwd,
            env,
            Whose::AgentsOwn,
            ChargeRule::DeferToContinueGate,
            (&live, "chatgpt"),
        )
        .map(|_| same)
    }

    pub(crate) fn check_own_codex_payer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        id: &str,
    ) -> Result<()> {
        let codex = self.codex_resume_billing(row, id, true)?;
        let start = Start::Unpressed {
            renew_charges: false,
        };
        self.route_for(row, cwd, env, start, Whose::AgentsOwn, codex)
            .map_err(|cause| left_out(row, cause))
    }

    fn payer_checked(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
        whose: Whose,
    ) -> Result<()> {
        let start = Start::Unpressed {
            renew_charges: false,
        };
        self.route(row, cwd, billing, start, whose)
            .map_err(|cause| left_out(row, cause))
    }

    /// `check_new_session` with the answers of `recovery_route`.
    pub(crate) fn unpressed_route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> std::result::Result<(), RouteFailure> {
        self.route_for(
            row,
            cwd,
            billing.env,
            Start::Automatic,
            Whose::Any,
            CodexBilling::New,
        )
    }

    /// The billing route and the sign-in an unattended launch on the saved
    /// account would use, by the checks a move applies to its target
    /// (accounts.md 5.3): a usable home, a subscription without overage, a
    /// verified billing route, and the sign-in the client reports now.
    pub(crate) fn new_plan_route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
    ) -> std::result::Result<(), RouteFailure> {
        self.route_for(row, cwd, env, Start::Again, Whose::Any, CodexBilling::New)
    }

    pub(crate) fn recovery_route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> std::result::Result<(), RouteFailure> {
        self.route(row, cwd, billing, Start::Again, Whose::Any)
    }

    /// `recovery_route` for a start that rests on an announced time alone: the client is asked who
    /// is signed in right before it.
    pub(crate) fn time_route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> std::result::Result<(), RouteFailure> {
        self.route(row, cwd, billing, Start::ByTime, Whose::Any)
    }

    /// Check the payer of the session's own account. A kept try after another account's reset
    /// needs a live sign-in and its own charge check when evidence is missing or expired.
    pub(crate) fn own_recovery_route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        codex: CodexBilling<'_>,
        route: OwnRecoveryRoute,
        claude_sign_in: Option<&AccountSignIn>,
    ) -> std::result::Result<bool, RouteFailure> {
        let start = match route {
            OwnRecoveryRoute::Again => Start::Again,
            OwnRecoveryRoute::AfterOtherReset => Start::Unpressed {
                renew_charges: true,
            },
            OwnRecoveryRoute::ByTime => Start::ByTime,
        };
        self.route_answer(
            row,
            cwd,
            env,
            (start, claude_sign_in),
            Whose::AgentsOwn,
            codex,
        )
    }

    fn route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
        start: Start,
        whose: Whose,
    ) -> std::result::Result<(), RouteFailure> {
        self.route_for(
            row,
            cwd,
            billing.env,
            start,
            whose,
            CodexBilling::Move {
                openai: billing.codex_openai_thread,
            },
        )
    }

    pub(crate) fn antigravity_move_route(
        &self,
        row: &AccountRecord,
        env: &Environment,
        budget: Option<Duration>,
    ) -> std::result::Result<(), RouteFailure> {
        self.require_account_home(row)
            .map_err(|_| RouteFailure::GiveUp(RecoveryEndReason::Home))?;
        if matches!(
            row.account.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        ) {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::SignIn));
        }
        if row.account.has_no_plan() {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::BillingRoute));
        }
        if !non_metered(row) {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::Metered));
        }
        billing_route::antigravity_settings(self, row)
            .and_then(|()| billing_route::antigravity_version(self, env, budget))
            .map_err(|cause| match cause {
                AntigravityRefusal::ExtraCharges => {
                    RouteFailure::GiveUp(RecoveryEndReason::Metered)
                }
                AntigravityRefusal::SubscriptionUnverified => RouteFailure::Wait(cause.reason()),
                _ => RouteFailure::GiveUp(RecoveryEndReason::BillingRoute),
            })
    }

    fn route_for(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        start: Start,
        whose: Whose,
        codex: CodexBilling<'_>,
    ) -> std::result::Result<(), RouteFailure> {
        self.route_answer(row, cwd, env, (start, None), whose, codex)
            .map(drop)
    }

    /// Whether the client named its subscription, after passing the billing-route checks.
    fn route_answer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        (start, claude_sign_in): (Start, Option<&AccountSignIn>),
        whose: Whose,
        codex: CodexBilling<'_>,
    ) -> std::result::Result<bool, RouteFailure> {
        if row.account.client == AccountClient::Antigravity {
            return self
                .antigravity_move_route(row, env, Some(self.accounts.vendor_timeout))
                .map(|()| false);
        }
        self.route_stands(row, cwd, env, whose, codex)?;
        match self.live_sign_in(row, cwd, start, false, claude_sign_in)? {
            Some((live, method)) => self.payer_from_sign_in(
                row,
                cwd,
                env,
                whose,
                ChargeRule::RequireNonMetered,
                (&live, method),
            ),
            None => Ok(false),
        }
    }

    fn payer_from_sign_in(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        whose: Whose,
        charge_rule: ChargeRule,
        (live, method): (&AccountSignIn, &str),
    ) -> std::result::Result<bool, RouteFailure> {
        match live.state {
            SignInState::SignedIn if live.method.as_deref() == Some(method) => {
                if row.account.client == AccountClient::Codex {
                    let wait = || RouteFailure::Wait("sign_in_check");
                    let store = self.store_handle().ok_or_else(wait)?;
                    let current = get(&store.lock().expect("store poisoned"), &row.account.id)
                        .map_err(|_| wait())?;
                    if current.file_id != row.file_id
                        || current.profile_retired
                        || !same_codex_payer(&current.account.sign_in, live)
                        || charge_rule == ChargeRule::DeferToContinueGate
                            && current.charges.codex_scope_broken()
                    {
                        return Err(wait());
                    }
                    if charge_rule == ChargeRule::RequireNonMetered && !non_metered(&current) {
                        return Err(RouteFailure::GiveUp(RecoveryEndReason::Metered));
                    }
                }
                Ok(true)
            }
            _ if whose == Whose::AgentsOwn
                && names_a_token(row, live)
                && self.token_in_settings(row, cwd, env) =>
            {
                Ok(false)
            }
            SignInState::Unknown => Err(RouteFailure::Wait("sign_in_check")),
            SignInState::SignedIn => Err(RouteFailure::GiveUp(RecoveryEndReason::BillingRoute)),
            _ => Err(RouteFailure::GiveUp(RecoveryEndReason::SignIn)),
        }
    }

    /// Who pays for the next turn of an agent of Claude Code on the account that it works on (accounts.md
    /// 1.7). That is asked only to tell a change since the agent was started. So an account that can
    /// charge extra is asked like any other, since the agent was started under exactly that, and a
    /// stored word that nobody is signed in does not stand in for the client. Only a payer with a name
    /// is another one. Whatever else keeps the plan from being confirmed, a folder that is gone, no
    /// program or nobody signed in, names none.
    pub(crate) fn pays_now(&self, row: &AccountRecord, cwd: &Path, env: &Environment) -> PaysNow {
        let whose = Whose::AgentsOwn;
        let shown = self.route_shown(row, cwd, &mut env.clone(), CodexBilling::New, whose);
        if row.account.has_no_plan() || matches!(shown, Err(NoPlan::Named(..))) {
            return PaysNow::Named;
        }
        if shown.is_err()
            || self.require_account_home(row).is_err()
            || self.account_view(row.clone()).home.state != HomeState::Ok
        {
            return PaysNow::Untold(None);
        }
        let start = Start::Unpressed {
            renew_charges: false,
        };
        // `payer_from_sign_in` is the one comparison of the client's sign-in with the account. It gives
        // one refusal for every end of a sign-in, so which end it was is read here. The charge rule
        // refuses nothing: the agent was started under the charges of this account.
        let ended = self
            .live_sign_in(row, cwd, start, false, None)
            .and_then(|live| {
                let Some((live, method)) = live else {
                    return Ok(None);
                };
                let rule = ChargeRule::DeferToContinueGate;
                match self.payer_from_sign_in(row, cwd, env, whose, rule, (&live, method)) {
                    Ok(_) => Ok(None),
                    Err(RouteFailure::GiveUp(RecoveryEndReason::SignIn)) => Ok(Some(live.state)),
                    Err(cause) => Err(cause),
                }
            });
        let over = match ended {
            Ok(None) => return PaysNow::Plan,
            // A client that says nothing leaves open what it named before.
            Err(RouteFailure::Wait(_)) => return PaysNow::Untold(None),
            // After it has refused a sign-in, the client says no more than that nobody is signed in.
            Ok(Some(state)) => signed_out(row.account.sign_in.state)
                .filter(|stored| *stored == SignedOut::Expired)
                .or_else(|| signed_out(state)),
            Err(RouteFailure::GiveUp(_)) => None,
        };
        if self.payers(row, cwd, env).is_empty() {
            PaysNow::Untold(over)
        } else {
            PaysNow::Another(over)
        }
    }

    /// The limits and the word about extra charges are those of one sign-in (accounts.md 1.7). Where
    /// the client has just said that it is over and adehq did not know, they go now, whoever else pays
    /// there meanwhile. Where it names the plan after that, they are read anew before its word counts:
    /// once, since the new sign-in is stored first. A reading that fails leaves them unknown and holds
    /// nothing. `asked`: the account as it was before the question, and the answer is about that one
    /// alone. Nothing where the client has said that a sign-in is over in whose place adehq has stored
    /// another one since, and nothing where it names the plan for a folder or a sign-in that is not the
    /// account's any more: such an answer is late, and the client is asked again.
    pub(crate) fn renews_what_is_known(
        &self,
        asked: &AccountRecord,
        said: PaysNow,
    ) -> Option<PaysNow> {
        let id = &asked.account.id;
        if let PaysNow::Another(Some(why)) | PaysNow::Untold(Some(why)) = said {
            let of_this_one = self.sign_in_is_over(asked, why == SignedOut::Expired);
            if of_this_one.is_err() {
                self.trace("changed_payer.sign_out_failed");
            }
            return of_this_one.unwrap_or(true).then_some(said);
        }
        if said != PaysNow::Plan {
            return Some(said);
        }
        let over_now = || {
            let handle = self.store_handle()?;
            let stored = get(&handle.lock().expect("store poisoned"), id).ok()?;
            signed_out(stored.account.sign_in.state)
        };
        if signed_out(asked.account.sign_in.state).is_none() {
            // A sign-in that ended while the question was open is for the next question to renew.
            return over_now().is_none().then_some(said);
        }
        // A token of the settings is no sign-in of the folder.
        if !self.accounts.proofs.names_the_plan(asked) {
            return Some(said);
        }
        match self.store_live_claude_sign_in(asked, by_answer(now())) {
            Renewal::Saved => {
                let _ = self.read_limits_beside_session(id);
                // It can be over again by now.
                Some(over_now().map_or(said, |why| PaysNow::Untold(Some(why))))
            }
            Renewal::AlreadySo => Some(said),
            Renewal::Superseded => None,
        }
    }

    /// Who is signed in now, before a start that an agent asked for (accounts.md 4.4). Nothing is refused
    /// for what the account costs: the start goes on to the approval, which goes by what is known of the
    /// account. A key is remembered for that (`Proofs`). One of Claude Code is not stored, so that the
    /// next question can take it back.
    pub(crate) fn ask_agents_payer(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
    ) -> Result<()> {
        // The approval knows of these without the client.
        if row.account.has_no_plan() {
            return Ok(());
        }
        let shown = self.route_shown(
            row,
            cwd,
            &mut env.clone(),
            CodexBilling::New,
            Whose::AgentsOwn,
        );
        if matches!(shown, Err(NoPlan::Named(..))) {
            return Ok(());
        }
        let start = Start::Unpressed {
            renew_charges: false,
        };
        let live = match self.live_sign_in(row, cwd, start, true, None) {
            Ok(Some((live, _))) => live,
            // The launch says itself that there is no program, and a client that gives no numbers has
            // named a plan.
            Ok(None)
            | Err(RouteFailure::GiveUp(
                RecoveryEndReason::ClientNotInstalled | RecoveryEndReason::Forwarded(_),
            )) => return Ok(()),
            Err(cause) => return Err(left_out(row, cause)),
        };
        match live.state {
            SignInState::SignedIn => Ok(()),
            SignInState::Unknown => Err(left_out(row, RouteFailure::Wait("sign_in_check"))),
            _ => {
                let cause = RouteFailure::GiveUp(RecoveryEndReason::SignIn);
                Err(left_out(row, cause))
            }
        }
    }

    /// Only over the sign-in that the client was asked about. The launch of Codex stores its answer too,
    /// and would ask once more without the time of this one.
    fn store_live_codex_sign_in(
        &self,
        row: &AccountRecord,
        live: AccountSignIn,
        store_named: bool,
        payer_revision: u64,
    ) -> Result<()> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let mut store = handle.lock().expect("store poisoned");
        let mut current = get(&store, &row.account.id)?;
        if current.file_id != row.file_id || current.profile_retired {
            return Err(skipped(&row.account.id, MoveSkipReason::Home));
        }
        self.require_account_home(&current)?;
        if store.codex_payer_revision(&row.account.id) != payer_revision {
            return Err(skipped(
                &row.account.id,
                MoveSkipReason::BillingRouteUnknown,
            ));
        }
        let scope_broken = current.charges.codex_scope_broken();
        if current.account.sign_in != row.account.sign_in
            || scope_broken != row.charges.codex_scope_broken()
        {
            // Another observation won while this question was open.
            return if !scope_broken && same_codex_payer(&current.account.sign_in, &live) {
                Ok(())
            } else {
                Err(skipped(
                    &row.account.id,
                    MoveSkipReason::BillingRouteUnknown,
                ))
            };
        }
        let save_sign_in = chatgpt_sign_in(&live) || store_named && current.account.sign_in != live;
        let at = now();
        let saved = if save_sign_in {
            store
                .save_live_codex_payer(&mut current, live, at)
                .map(|()| true)
        } else {
            store.retire_codex_charge_scope(&mut current, at)
        };
        if saved.map_err(super::store_error)? {
            self.publish_account_after_limit_answer(&store, current);
        }
        Ok(())
    }

    /// Store the sign-in that Claude Code names now in place of the one that adehq knew to be over when
    /// it asked. `asked`: the account as it was then. It is stored only for the same folder, which still
    /// stands at its path, and over the same sign-in. Whatever cannot be stored so is superseded.
    fn store_live_claude_sign_in(&self, asked: &AccountRecord, live: AccountSignIn) -> Renewal {
        #[cfg(test)]
        crate::pty::tests_hook::passes("claude sign-in renewal", &asked.account.id);
        let Some(handle) = self.store_handle() else {
            return Renewal::Superseded;
        };
        let mut store = handle.lock().expect("store poisoned");
        let Ok(mut current) = get(&store, &asked.account.id) else {
            return Renewal::Superseded;
        };
        if current.file_id != asked.file_id
            || current.profile_retired
            || self.require_account_home(&current).is_err()
        {
            return Renewal::Superseded;
        }
        if current.account.sign_in != asked.account.sign_in {
            // Another observation won while this question was open. One that ended meanwhile is for the
            // next question, and a key is no plan.
            let sign_in = &current.account.sign_in;
            let on_the_plan =
                sign_in.state == SignInState::SignedIn && current.account.payer() == Payer::Plan;
            return if on_the_plan {
                Renewal::AlreadySo
            } else {
                Renewal::Superseded
            };
        }
        match store.save_account_sign_in(&mut current, live, now()) {
            Ok(true) => {
                self.publish_account_after_limit_answer(&store, current);
                Renewal::Saved
            }
            Ok(false) | Err(_) => Renewal::Superseded,
        }
    }

    /// The refusal of a target whose client did not say who is signed in, and whether its limits are
    /// unread too. `marked` by the core itself, to ask such an account again (5.3), and for an agent's
    /// press, whose refusal then says that the client did not answer.
    fn silent_target(
        &self,
        row: &AccountRecord,
        marked: bool,
    ) -> (crate::wire::common::Error<ErrorCode>, bool) {
        let full = self.target_verdict(row) == LimitVerdict::Full;
        let reason = if full {
            MoveSkipReason::ReadingFull
        } else {
            MoveSkipReason::ReadingUnknown
        };
        let mut refusal = skipped(&row.account.id, reason);
        if marked && !full {
            refusal.details.insert(UNANSWERED.into(), json!(true));
        }
        (refusal, !full)
    }

    /// Leave the stored sign-in available for a later live check when this reply has no ChatGPT
    /// account. Retire the charge answer before the caller can use it.
    fn live_codex_sign_in(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        store_named: bool,
        press_deadline: Option<Instant>,
    ) -> Result<Option<AccountSignIn>> {
        let timeout = self.accounts.vendor_timeout;
        let handle = self.store_handle().ok_or_else(internal)?;
        let payer_revision = handle
            .lock()
            .expect("store poisoned")
            .codex_payer_revision(&row.account.id);
        let at = now();
        let reply = match press_deadline {
            Some(until) => {
                let until = until.min(Instant::now() + timeout);
                super::codex::sign_in_until(&self.platform, row, cwd, until, at)
            }
            None => super::codex::sign_in_at(&self.platform, row, cwd, timeout, at),
        };
        let Some(live) = reply else {
            return Ok(None);
        };
        if store_named
            || !chatgpt_sign_in(&live)
            || row.charges.codex_scope_broken()
            || !same_codex_payer(&row.account.sign_in, &live)
        {
            let store_named = store_named && live.state == SignInState::SignedIn;
            self.store_live_codex_sign_in(row, live.clone(), store_named, payer_revision)?;
        }
        if live.state != SignInState::Unknown {
            self.client_told(row, &live, None);
        }
        Ok(Some(live))
    }

    /// A held start already chose this payer. Observe it again without selecting a route
    /// or granting permission to charge. The ordinary start gates still decide that.
    pub(crate) fn held_codex_payer_matches(
        &self,
        row: &AccountRecord,
        cwd: &Path,
    ) -> Result<Option<bool>> {
        self.live_codex_sign_in(row, cwd, false, None)
            .map(|live| live.map(|live| same_codex_payer(&row.account.sign_in, &live)))
    }

    /// The sign-in that the client names now, and the one of a plan. `None`: this client has no report
    /// of it. When an agent asks to start, keep the named Codex sign-in for the approval.
    fn live_sign_in(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        start: Start,
        store_named: bool,
        claude_sign_in: Option<&AccountSignIn>,
    ) -> std::result::Result<Option<(AccountSignIn, &'static str)>, RouteFailure> {
        Ok(match row.account.client {
            AccountClient::ClaudeCode => {
                match self.live_claude_sign_in(row, cwd, start, claude_sign_in) {
                    Ok(Live::SignIn(live)) => Some((live, CLAUDE_PLAN_METHOD)),
                    Ok(Live::Nobody(ended)) => Some((ended, CLAUDE_PLAN_METHOD)),
                    // The client has answered, so nobody waits for it.
                    Ok(Live::NoNumbers) => {
                        let why = RecoveryEndReason::Forwarded(NO_NUMBERS.into());
                        return Err(RouteFailure::GiveUp(why));
                    }
                    Ok(Live::NoAnswer | Live::Silent) | Err(_) => {
                        // A program that is not there gives no answer either, and no later check
                        // brings one: a launch would be refused for good, and so is this.
                        return Err(if self.claude_missing() {
                            RouteFailure::GiveUp(RecoveryEndReason::ClientNotInstalled)
                        } else {
                            // No answer from the client: ask again at the next check.
                            RouteFailure::Wait("sign_in_check")
                        });
                    }
                }
            }
            AccountClient::Codex => Some((
                self.live_codex_sign_in(row, cwd, store_named, None)
                    .map_err(|_| RouteFailure::Wait("sign_in_check"))?
                    .unwrap_or_else(|| AccountSignIn {
                        state: SignInState::Unknown,
                        ..row.account.sign_in.clone()
                    }),
                "chatgpt",
            )),
            _ => None,
        })
    }

    /// The part of `own_recovery_route` that asks no client.
    pub(crate) fn recovery_route_stands(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        codex: CodexBilling<'_>,
    ) -> std::result::Result<(), RouteFailure> {
        if row.account.client == AccountClient::Antigravity {
            return self.antigravity_move_route(row, env, None);
        }
        self.route_stands(row, cwd, env, Whose::AgentsOwn, codex)
    }

    fn route_stands(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &Environment,
        whose: Whose,
        codex: CodexBilling<'_>,
    ) -> std::result::Result<(), RouteFailure> {
        self.require_account_home(row)
            .map_err(|_| RouteFailure::GiveUp(RecoveryEndReason::Home))?;
        let view = self.account_view(row.clone());
        if view.home.state != HomeState::Ok {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::Home));
        }
        if matches!(
            view.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        ) {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::SignIn));
        }
        if row.account.has_no_plan() {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::BillingRoute));
        }
        if !non_metered(row) {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::Metered));
        }
        if self
            .route_shown(row, cwd, &mut env.clone(), codex, whose)
            .is_err()
        {
            return Err(RouteFailure::GiveUp(RecoveryEndReason::BillingRoute));
        }
        Ok(())
    }

    /// The verdict of a stored reading with the move's freshness limit.
    pub(crate) fn move_verdict(&self, reading: Option<AccountLimitReading>) -> LimitVerdict {
        let Some(mut reading) = reading else {
            return LimitVerdict::Unknown;
        };
        self.accounts
            .limits
            .refresh_verdict(&mut reading, now(), true);
        reading.verdict
    }
}
