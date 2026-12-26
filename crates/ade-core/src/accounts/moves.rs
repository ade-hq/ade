//! The admission rule of accounts.md 5.3 for a move by hand, and the
//! evidence a move carries away from the account it leaves.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use ade_platform::Environment;
use serde_json::json;

use super::{
    Result,
    claude_question::{Live, Start, Word},
    gate::Gates,
    get, invalid,
    launch::plain_home,
};
use crate::{
    ipc::{error, internal},
    store::AccountRecord,
    supervisor::{Service, now},
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountLimitReading, HomeLocation, HomeState, LimitSource,
            LimitVerdict, MoveSkipReason, Payer, SignInState, parse_limit_timestamp,
        },
        agents::RolePermission,
        common::{Error, ErrorCode},
    },
};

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

/// In the details of a skip: the client on the account did not answer in time.
const UNANSWERED: &str = "unanswered";

/// The refusal of a start for which the client's word about who pays is too old or missing.
const WORD_AGED: &str = "sign_in_aged";

pub(crate) fn word_aged(refusal: &Error<ErrorCode>) -> bool {
    let why = refusal.details.get("recovery");
    why.and_then(serde_json::Value::as_str) == Some(WORD_AGED)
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
    if refusal.is_some_and(|refusal| refusal.details.contains_key(UNANSWERED)) {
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

/// Before S4 enforces a project cap, no cap exists and none is enforced
/// (accounts.md 5.1), so `enforced_cap` is always missing.
fn metered(account: &str, confirm_spend: bool) -> crate::wire::common::Error<ErrorCode> {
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

/// The owner's word on the account, and the client's: ADE does not know the cost of one that the
/// plan may not choose by itself or what is left, whatever kind the account was stored with.
fn non_metered(row: &AccountRecord) -> bool {
    !row.account.is_metered() && row.account.client.definition().capabilities.plan_may_choose
}

/// The refusal of a move's target that is not a subscription without
/// overage, for the check that runs where the spawn is committed.
pub(crate) fn metered_refusal(
    row: &AccountRecord,
) -> Option<crate::wire::common::Error<ErrorCode>> {
    (!non_metered(row)).then(|| metered(&row.account.id, false))
}

/// What keeps an agent from coming back by itself on the account it had.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeptBack {
    /// The client says that a key pays there now.
    PaidKey,
    /// The client did not say who is signed in.
    SignInUnknown,
}

/// Whether the sign-in that the client tells is the plan's own. `Err` as in `recovery_route`.
pub(super) fn of_the_plan(
    row: &AccountRecord,
    live: Live,
) -> std::result::Result<(), (bool, &'static str)> {
    let method = match row.account.client {
        AccountClient::Codex => "chatgpt",
        _ => "claude.ai",
    };
    let live = match live {
        Live::SignIn(live) => live,
        Live::Nobody => return Err((false, "sign_in")),
        // No answer from the client: ask again at the next check.
        Live::NoAnswer => return Err((true, "sign_in_check")),
    };
    match live.state {
        SignInState::SignedIn if live.method.as_deref() == Some(method) => Ok(()),
        SignInState::Unknown => Err((true, "sign_in_check")),
        SignInState::SignedIn => {
            let mut account = row.account.clone();
            account.sign_in = live;
            let key = account.payer() == Payer::Key;
            Err((false, if key { "metered" } else { "billing_route" }))
        }
        _ => Err((false, "sign_in")),
    }
}

/// Why the plan leaves an account out for a start, from what `recovery_route` told of it.
fn not_of_the_plan(
    row: &AccountRecord,
    (passes, reason): (bool, &'static str),
) -> Error<ErrorCode> {
    let mut refusal = skipped(
        &row.account.id,
        match reason {
            "home" => MoveSkipReason::Home,
            "sign_in" => MoveSkipReason::SignedOut,
            "metered" => MoveSkipReason::Metered,
            "billing_route" => MoveSkipReason::BillingRouteUnknown,
            _ => MoveSkipReason::ReadingUnknown,
        },
    );
    if passes {
        refusal.details.insert(UNANSWERED.into(), json!(true));
    }
    refusal
}

impl Service {
    pub(crate) fn move_billing_verified(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> bool {
        self.prepare_move_billing(
            row,
            cwd,
            &mut billing.env.clone(),
            billing.codex_openai_thread,
        )
    }

    pub(crate) fn prepare_move_billing(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        env: &mut Environment,
        codex_openai_thread: bool,
    ) -> bool {
        non_metered(row)
            && self.account_home(row).is_some_and(|home| {
                super::billing_route::prepare(
                    self,
                    row.account.client,
                    &home,
                    cwd,
                    env,
                    codex_openai_thread,
                )
            })
    }

    /// The launch applies the shared SQLite directory only for enrolled, intact Codex homes.
    pub(crate) fn check_codex_move_home(&self, row: &AccountRecord) -> Result<()> {
        if row.account.client == AccountClient::Codex && self.codex_sqlite(row)?.is_none() {
            return Err(plain_refusal());
        }
        Ok(())
    }

    /// The owner's target against the four checks of accounts.md 5.3, then the
    /// gates of 4.4. Check 4 comes before check 3, so a metered target says so
    /// whatever its reading. The returned row is the target as it stood after
    /// its limits were read.
    pub(crate) fn admit_move_target(&self, request: &TargetRequest<'_>) -> Result<AccountRecord> {
        self.check_move_target(request, Asks::All)
    }

    /// The same between the stop and the start on the target, where nobody waits for a client.
    pub(crate) fn recheck_move_target(&self, request: &TargetRequest<'_>) -> Result<AccountRecord> {
        self.check_move_target(request, Asks::Nothing)
    }

    /// The managed evaluator has already checked current room and may have
    /// refreshed the reading. Keep valid report evidence on platforms where a
    /// standalone probe cannot run, and read again if that evidence went stale.
    pub(crate) fn admit_managed_move_target(
        &self,
        request: &TargetRequest<'_>,
    ) -> Result<AccountRecord> {
        self.check_move_target(request, Asks::SignIn)
    }

    fn check_move_target(&self, request: &TargetRequest<'_>, asks: Asks) -> Result<AccountRecord> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let id = request.target;
        let (row, source, departure) = {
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
        // 2. A departure holds until its window resets. One without an end
        // holds until a later reading shows room, which check 3 asks for; for Qwen Code, which
        // has no reading to show room, until a successful subscription turn on the account
        // ends it (`apply_qwen_effect`), and a sign-in change does not.
        match departure {
            Some(Some(until)) if until > now() => {
                return Err(skipped(id, MoveSkipReason::LeftOnLimit));
            }
            Some(None) if request.client == AccountClient::QwenCode => {
                return Err(skipped(id, MoveSkipReason::LeftOnLimit));
            }
            _ => {}
        }
        // 4. Non-metered is a positive finding: a subscription whose owner
        // said it has no overage, and the sign-in the client reports now.
        if !non_metered(&row) {
            return Err(metered(id, request.confirm_spend));
        }
        if let Some(billing) = request.billing
            && !self.move_billing_verified(&row, request.cwd, billing)
        {
            return Err(skipped(id, MoveSkipReason::BillingRouteUnknown));
        }
        // Qwen Code has no status command to ask (accounts.md 5.3): check 1 has read its stored
        // sign-in, and no program of it runs here.
        if asks != Asks::Nothing && request.client == AccountClient::ClaudeCode {
            let start = if request.billing.is_some() {
                Start::Automatic
            } else {
                Start::ByHand
            };
            match self.live_claude_sign_in(&row, request.cwd, start)? {
                Live::SignIn(live)
                    if live.state == SignInState::SignedIn
                        && live.method.as_deref() == Some("claude.ai") => {}
                // A plan pays, and adehq cannot tell whose.
                Live::SignIn(live) if live.method.as_deref() == Some("oauth_token") => {
                    return Err(skipped(id, MoveSkipReason::BillingRouteUnknown));
                }
                Live::SignIn(_) => return Err(metered(id, request.confirm_spend)),
                Live::Nobody => return Err(skipped(id, MoveSkipReason::SignedOut)),
                Live::NoAnswer => {
                    let row = get(&handle.lock().expect("store poisoned"), id)?;
                    let reason = match self.target_verdict(&row) {
                        LimitVerdict::Full => MoveSkipReason::ReadingFull,
                        _ => MoveSkipReason::ReadingUnknown,
                    };
                    let mut refusal = skipped(id, reason);
                    // Only the core itself reads this, to ask such an account again (5.3).
                    if start == Start::Automatic && reason == MoveSkipReason::ReadingUnknown {
                        refusal.details.insert(UNANSWERED.into(), json!(true));
                    }
                    return Err(refusal);
                }
            }
        }
        if asks != Asks::Nothing && request.client == AccountClient::Codex {
            let live = self.codex_sign_in(&row, request.cwd);
            if of_the_plan(&row, live).is_err() {
                return Err(metered(id, request.confirm_spend));
            }
        }
        // 3. A reading taken now, fresh for a move (accounts.md 4.2, 4.3).
        if asks == Asks::All
            || asks == Asks::SignIn && self.target_verdict(&row) == LimitVerdict::Unknown
        {
            let _ = self.read_account_limits(id);
        }
        let row = get(&handle.lock().expect("store poisoned"), id)?;
        // The owner can edit the account while its limits are read, and the
        // row after the reading is the one the move goes by.
        if !non_metered(&row) {
            return Err(metered(id, request.confirm_spend));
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
        } else {
            self.check_start_gates(id, request.project, Gates::Strict)?;
        }
        Ok(row)
    }

    /// Where the client looks for a session's history under this account: its
    /// own home, or the client's default one (accounts.md 5.5).
    pub(crate) fn account_home(&self, row: &AccountRecord) -> Option<PathBuf> {
        self.require_account_home(row).ok()?;
        if row.account.home.location == HomeLocation::ClientDefault {
            Some(self.platform.paths.home().join(".claude"))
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
        if row.account.client == AccountClient::QwenCode {
            return self.recovery_verdict(row);
        }
        self.accounts
            .limits
            .start_verdict(row.account.limits.as_ref(), now())
    }

    /// `recovery_route` for a new session that the plan is about to begin on another account, with
    /// the reason for which a move leaves that account out. As for a move, a client that has just
    /// been asked and ends soon is waited for.
    pub(crate) fn check_new_session(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> Result<()> {
        self.route(row, cwd, billing, Start::Automatic)
            .map_err(|why| not_of_the_plan(row, why))
    }

    /// Before a start that nobody pressed takes its locks: a client that has said nothing since the
    /// start was `due`, or whose word is too old for it by now, is asked. Called with no store lock
    /// held.
    pub(crate) fn renew_plan_word(&self, row: &AccountRecord, cwd: &Path, due: i64) -> Result<()> {
        if self.plan_told_lately(row, cwd, due).is_ok() {
            return Ok(());
        }
        self.plan_pays_now(row, cwd)
            .map_err(|why| not_of_the_plan(row, why))
    }

    /// Right before the spawn, under its locks: the start is refused unless the client has just said,
    /// after the start was `due`, that the plan pays. The caller then asks again.
    pub(crate) fn require_plan_word(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        due: i64,
    ) -> Result<Option<Word>> {
        self.plan_told_lately(row, cwd, due).map_err(|()| {
            error(
                ErrorCode::Conflict,
                "The client has to say again who is signed in",
                true,
                json!({"recovery": WORD_AGED}),
            )
        })
    }

    /// The billing route and the sign-in an unattended launch on the saved
    /// account would use, by the checks a move applies to its target
    /// (accounts.md 5.3): a usable home, a subscription without overage, a
    /// verified billing route, and the sign-in the client reports now. `Err`
    /// carries whether the trouble may pass by itself and the reason code.
    pub(crate) fn recovery_route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> std::result::Result<(), (bool, &'static str)> {
        self.route(row, cwd, billing, Start::Again)
    }

    /// `recovery_route` for a start that rests on an announced time alone: the client is asked who
    /// is signed in right before it.
    pub(crate) fn time_route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> std::result::Result<(), (bool, &'static str)> {
        self.route(row, cwd, billing, Start::ByTime)
    }

    fn route(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
        start: Start,
    ) -> std::result::Result<(), (bool, &'static str)> {
        self.recovery_route_stands(row, cwd, billing)?;
        self.plan_signed_in(row, cwd, start)
    }

    /// Whether the client says now that the plan's own sign-in would pay for a turn in `cwd`, asked
    /// before the core lets a running agent go on.
    pub(crate) fn plan_pays_now(
        &self,
        row: &AccountRecord,
        cwd: &Path,
    ) -> std::result::Result<(), (bool, &'static str)> {
        if !matches!(
            row.account.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) {
            return Ok(());
        }
        of_the_plan(row, self.sign_in_now(row, cwd))
    }

    /// What the client of Claude Code or Codex says now of who is signed in, for a start in `cwd`.
    pub(super) fn sign_in_now(&self, row: &AccountRecord, cwd: &Path) -> Live {
        if row.account.client != AccountClient::Codex {
            let live = self.live_claude_sign_in(row, cwd, Start::Again);
            return live.unwrap_or(Live::NoAnswer);
        }
        let interval = self.accounts.limits.min_interval_ms;
        if let Some(live) = self.accounts.signed_in.against(row, cwd, interval) {
            return live;
        }
        let asked = now();
        let live = self.codex_sign_in(row, cwd);
        self.note_sign_in(row, cwd, live, asked)
    }

    /// Whether an agent that comes back by itself on `row` goes by the word that its client has just
    /// given for `cwd`, which the spawn then requires: a key can have been signed in outside adehq
    /// since it ran there (accounts.md 5.3), and which has to come after the start became `due`.
    /// `Ok(None)`: an account that the core knows as paid was
    /// the person's choice, with nobody signed in the client says so itself, and a token is of a
    /// plan. `Err`: why it does not come back. A word of the last seconds is not asked for again.
    pub(crate) fn word_for_return(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        due: i64,
    ) -> std::result::Result<Option<i64>, KeptBack> {
        if !matches!(
            row.account.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) || row.account.kind != AccountKind::Subscription
            || row.account.payer() != Payer::Plan
        {
            return Ok(None);
        }
        if self.plan_told_lately(row, cwd, due).is_ok() {
            return Ok(Some(due));
        }
        match self.plan_pays_now(row, cwd) {
            Ok(()) => Ok(Some(due)),
            Err((true, _)) => Err(KeptBack::SignInUnknown),
            Err((false, "metered")) => Err(KeptBack::PaidKey),
            Err(_) => Ok(None),
        }
    }

    fn codex_sign_in(&self, row: &AccountRecord, cwd: &Path) -> Live {
        let (timeout, asked) = (self.accounts.vendor_timeout, now());
        let live = super::codex::sign_in_at(&self.platform, row, cwd, timeout, asked)
            .map_or(Live::NoAnswer, Live::SignIn);
        self.accounts.signed_in.note(row, cwd, live, asked)
    }

    fn plan_signed_in(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        start: Start,
    ) -> std::result::Result<(), (bool, &'static str)> {
        let live = match row.account.client {
            AccountClient::ClaudeCode => self
                .live_claude_sign_in(row, cwd, start)
                .unwrap_or(Live::NoAnswer),
            AccountClient::Codex => self.codex_sign_in(row, cwd),
            _ => return Ok(()),
        };
        of_the_plan(row, live)
    }

    /// The part of `recovery_route` that asks no client.
    pub(crate) fn recovery_route_stands(
        &self,
        row: &AccountRecord,
        cwd: &Path,
        billing: BillingCheck<'_>,
    ) -> std::result::Result<(), (bool, &'static str)> {
        self.require_account_home(row)
            .map_err(|_| (false, "home"))?;
        let view = self.account_view(row.clone());
        if view.home.state != HomeState::Ok {
            return Err((false, "home"));
        }
        if matches!(
            view.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        ) {
            return Err((false, "sign_in"));
        }
        if !non_metered(row) {
            return Err((false, "metered"));
        }
        if !self.move_billing_verified(row, cwd, billing) {
            return Err((false, "billing_route"));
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
