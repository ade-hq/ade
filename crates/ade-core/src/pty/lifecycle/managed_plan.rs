//! Prepare the native picker's inputs for an account-plan launch.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::accounts::{
    billing_route::{self, AntigravityReading, AntigravityRefusal, CodexBilling},
    extra_usage::{PressedLimitAnswer, PressedWait},
    moves::BillingCheck,
};
use crate::{
    accounts::{claude_usage, gate},
    pick::{
        self, Candidate, CapacityBlock, Decision, Effort, Hold, Inputs, Kind, OVERLOADED, Profile,
        Selection, Snapshot,
    },
    store::{
        AccountRecord, AccountStay, MoveLetter, MoveSkipBilling, StoreError, TerminalRecord,
        account_plan::{AccountPlan, AccountPlanSource, EffectiveAccountPlan},
    },
    supervisor::{duty, recovery_reason::RecoveryEndReason},
    wire::{
        accounts::{
            AccountBinding, AccountClient, AccountGateStop, AccountKind, AccountLimitReading,
            AccountModelOption, AccountMoveBlocked, AccountMoveEvidence, AccountMoveSkip,
            AccountOverage, AccountPlanGate, ExtraChargeSource, LimitGateState, LimitVerdict,
            MoveSignal, MoveSkipReason, Payer, ResolveArgs, SignInState, parse_limit_timestamp,
        },
        agents::{AdapterRole, AdapterSession},
        common::{Principal, PrincipalKind},
        control::ControlSet,
        terminals::Cwd,
    },
};

use super::{
    ErrorCode, Result, Service, SharedStore, Store, error, json,
    moves::{billing_environment, pin_plan_billing_route},
    now, store_failure,
};

mod bans;
mod charge_check;
pub(super) mod history;
pub(super) mod kept_off;
mod other_model;
pub(super) mod route;
pub(super) mod silence;
mod stored_token;
mod successor;
pub(super) mod unread;

pub(super) use bans::Launching;
use history::{Asked, Made};
use stored_token::NamedPlan;
pub(super) use stored_token::TokenQuestion;
pub(super) use successor::{
    chosen_client, failback, failback_overloaded_until, running_overloaded, start_fresh_on,
    successor, within_client,
};

/// The evaluator's reason for an account a choice leaves out.
const EXCLUDED: &str = "source_account";
const PROJECT_THRESHOLD: &str = "project_threshold_reached";
/// The evaluator's reason for an account on hold.
const HELD: &str = "account_held";
/// The evaluator's reason for a project on pause.
pub(super) const PAUSED: &str = "project_paused";

fn held_until(blockers: &[pick::Blocker]) -> Option<String> {
    blockers.iter().find_map(|blocker| match blocker.lifts {
        pick::Lifts::At(until) if blocker.reason == HELD => {
            Some(crate::supervisor::timestamp(until))
        }
        _ => None,
    })
}

/// Whether overload, a reserve or a project threshold can lift with time.
fn passes(reason: &str) -> bool {
    matches!(reason, OVERLOADED | PROJECT_THRESHOLD) || pick::SlowReason::blocks(reason)
}

/// The same, or the core has no reading to tell by.
fn passes_or_unread(reason: &str) -> bool {
    passes(reason) || unread_gate(reason)
}

fn unread_gate(reason: &str) -> bool {
    matches!(
        reason,
        "limits_unknown"
            | gate::VENDOR_UNKNOWN
            | "share_unknown"
            | "ceiling_unknown"
            | "overflow_maximum_unknown"
    )
}

/// The earliest next try after one that has just been made. Other agents use the account too, and
/// each use can move the end of its reserve on a little: without this every end would bring a try.
fn next_try() -> i64 {
    now().saturating_add(crate::supervisor::duty::DATED_RECHECK_MS)
}

/// When an account that only such blockers keep out can take the work again.
fn passing_end(blockers: &[pick::Blocker]) -> Option<String> {
    let ends = blockers.iter().map(|blocker| match blocker.lifts {
        pick::Lifts::At(until) if passes(blocker.reason) => Some(until),
        _ => None,
    });
    let ends = ends.collect::<Option<Vec<_>>>()?;
    ends.into_iter().max().map(crate::supervisor::timestamp)
}

pub(in crate::pty) fn read(store: &Store, project: &str) -> Result<Option<EffectiveAccountPlan>> {
    let saved = store
        .project_account_plan(project)
        .map_err(crate::store::dispatch_journal::at!())?;
    Ok(
        (saved.mode == crate::store::account_plan::AccountPlanMode::Managed).then_some(
            EffectiveAccountPlan {
                source: AccountPlanSource::Project,
                revision: saved.revision,
                plan: saved.plan,
            },
        ),
    )
}

/// A threshold move may also use the project's explicitly saved legacy list.
pub(super) fn read_for_move(store: &Store, project: &str) -> Result<Option<EffectiveAccountPlan>> {
    let plan = store
        .effective_account_plan(project)
        .map_err(crate::store::dispatch_journal::at!())?;
    Ok((!plan.plan.allowed.is_empty() || !plan.plan.overflow.is_empty()).then_some(plan))
}

fn still_saved(store: &Store, project: &str, expected: &EffectiveAccountPlan) -> Result<bool> {
    let current = if expected.source == AccountPlanSource::Legacy {
        read_for_move(store, project)?
    } else {
        read(store, project)?
    };
    Ok(current.as_ref() == Some(expected))
}

/// Whether the account that the stopped agent has left still keeps it down.
pub(super) fn source_blocked(
    service: &Service,
    store: &Store,
    (project, role): (&str, &str),
    account: &str,
    stop: (&str, u64),
) -> Result<bool> {
    let Some(plan) = read_for_move(store, project)?.filter(|plan| plan.plan.auto_move) else {
        return Ok(false);
    };
    let Some(row) = store.account(account).map_err(store_failure)? else {
        return Ok(true);
    };
    if store
        .outside_plan(&plan.plan, role, account)
        .map_err(store_failure)?
    {
        return Ok(true);
    }
    if stop_stands(store, project, stop, &row, &service.accounts.limits)? {
        return Ok(true);
    }
    let fresh_ms = service.accounts.limits.fresh_ms;
    let checks = gate::checks(store, &row, Some(project), now(), fresh_ms);
    Ok(gate::stopping(checks.map_err(store_failure)?).is_some())
}

/// Whether the limit that stopped this generation still stands on its account, `row`: until the
/// reset that the stop has named, unless something has lifted it before.
fn stop_stands(
    store: &Store,
    project: &str,
    (terminal, generation): (&str, u64),
    row: &AccountRecord,
    limits: &crate::accounts::limits::Policy,
) -> Result<bool> {
    let fresh_ms = limits.fresh_ms;
    let adapter = store
        .claude_generation(terminal, generation)
        .map_err(store_failure)?;
    let Some(stop) = adapter.and_then(|adapter| adapter.binding.gate_stop) else {
        return Ok(false);
    };
    if stop.gate == gate::GateKind::ProjectThreshold {
        return gate::threshold::check(store, row, project, now(), fresh_ms)
            .map(|check| check.is_some())
            .map_err(store_failure);
    }
    // The start bound is asked again, with the proof of this moment that lifts or keeps it.
    if stop.gate == gate::GateKind::StartBound {
        return Ok(gate::start_bound::held_under(limits, row, now()).is_some());
    }
    let reset = stop.resets_at.as_deref().and_then(parse_limit_timestamp);
    if reset.is_none_or(|reset| reset <= now()) {
        return Ok(false);
    }
    let since = since_stop(store, project, (terminal, generation), &stop, row);
    Ok(since.map_err(store_failure)? == SinceStop::Nothing)
}

/// Whether the account of an agent stopped at the start bound was asked after its stop, at `ended`,
/// and stands below the bound now. Only a reading that measured says so: one without a window, or
/// one that has gone stale, shows no room.
pub(crate) fn room_at_start_bound(
    service: &Service,
    store: &Store,
    ended: Option<i64>,
    account: &str,
) -> std::result::Result<bool, StoreError> {
    let Some(row) = store.account(account)? else {
        return Ok(false);
    };
    let Some(reading) = &row.account.limits else {
        return Ok(false);
    };
    let asked = store.limit_evidence_at(account, reading)?;
    if asked.zip(ended).is_none_or(|(asked, ended)| asked <= ended) {
        return Ok(false);
    }
    let at = now();
    Ok(service.start_verdict_at(&row, at) == LimitVerdict::Room
        && gate::used_up(&row, at).is_none()
        && gate::start_bound::held(service, &row, at).is_none())
}

/// What has come since a stop that could lift its limit before the reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SinceStop {
    /// The numbers can be gone by now: a client that is too old takes them away.
    Nothing,
    /// Room that was asked for after the stop, however long ago. Room from before it is older than
    /// the limit.
    Room,
    /// The person has raised the bound or taken it away.
    Raised,
}

/// Whether room was asked for on the account of this stopped agent after its stop, at `ended`.
/// A reading from before that says nothing, so the plan is not read for it.
pub(crate) fn room_since_stop(
    store: &Store,
    project: &str,
    (stopped, ended): ((&str, u64), Option<i64>),
    stop: &AccountGateStop,
    account: &str,
) -> std::result::Result<bool, StoreError> {
    let Some(row) = store.account(account)? else {
        return Ok(false);
    };
    let Some(reading) = &row.account.limits else {
        return Ok(false);
    };
    let asked = store.limit_evidence_at(account, reading)?;
    if asked.zip(ended).is_none_or(|(asked, ended)| asked <= ended) {
        return Ok(false);
    }
    if stop.gate == gate::GateKind::ProjectThreshold {
        let at = now();
        let fresh_ms = store.account_reading_fresh_ms;
        let limit = store.limit_policy(Some(project))?.effective.used_percent;
        return Ok(gate::used_up(&row, at).is_none()
            && gate::threshold::room_evidence(reading, limit, at, fresh_ms)
            && gate::threshold::check(store, &row, project, at, fresh_ms)?.is_none());
    }
    Ok(since_stop(store, project, stopped, stop, &row)? == SinceStop::Room)
}

fn since_stop(
    store: &Store,
    project: &str,
    (terminal, generation): (&str, u64),
    stop: &AccountGateStop,
    row: &AccountRecord,
) -> std::result::Result<SinceStop, StoreError> {
    let reading = row.account.limits.as_ref();
    // The numbers count as they were when they were read: they do not grow too old here.
    let read = reading.and_then(|reading| parse_limit_timestamp(&reading.read_at));
    let checks = gate::checks(
        store,
        row,
        Some(project),
        read.unwrap_or_else(now),
        i64::MAX,
    )?;
    let bound =
        (checks.iter()).find(|check| check.kind == stop.gate && check.limit <= stop.limit_percent);
    let Some(bound) = bound else {
        // Nobody can take away the limit of the vendor: without its check nobody knows it.
        return Ok(if stop.gate == gate::GateKind::VendorLimit {
            SinceStop::Nothing
        } else {
            SinceStop::Raised
        });
    };
    let Some(reading) = reading.filter(|_| bound.gate.state == LimitGateState::Under) else {
        return Ok(SinceStop::Nothing);
    };
    let asked = store.limit_evidence_at(&row.account.id, reading)?;
    let ended = store
        .generation(terminal, generation)?
        .and_then(|record| record.ended_at);
    let after = asked.zip(ended).is_some_and(|(asked, ended)| asked > ended);
    Ok(if after {
        SinceStop::Room
    } else {
        SinceStop::Nothing
    })
}

/// The account of a start in a project on all accounts where no checked one can do this work: the
/// person has not said yet that they bring no extra charges. The start then goes as it does in a
/// project without a plan, and an agent's start asks the person first (accounts.md 3.4). A checked
/// account that has no room now is a refusal of the plan as ever, and one known to charge extra is
/// never taken here: it starts only what names it. So does one signed in with a token, since adehq
/// cannot tell whose plan it is, unless it is `own`, where the session to go on already lives.
///
/// A token that brings no extra charges is no checked account for a person's start or for an agent
/// that works elsewhere, which cannot take it. An agent on it starts another one there, and what
/// adehq starts by itself goes to no open account because of it.
///
/// Where adehq can never see who pays (`payer_shown`), the plan takes the account for nobody,
/// whatever the person has said of extra charges. So it keeps no start of a person or an agent from
/// another account, and is itself as one that nobody has checked.
///
/// `bound` is the client that the request or the person holds to, `usual` the one it starts with
/// when nothing holds it.
pub(super) fn unchecked_account(
    service: &Service,
    store: &Store,
    (project, plan): (&str, &AccountPlan),
    kind: Kind,
    (bound, usual): (Option<AccountClient>, Option<AccountClient>),
    own: Option<&str>,
    asker: &Asker,
) -> Result<Option<(AccountClient, String)>> {
    if plan.accounts.is_none() {
        return Ok(None);
    }
    let policy = load(service, store)?;
    let options = policy.options(project, kind);
    let does = |client| match bound {
        Some(bound) => bound == client,
        None => options.iter().any(|option| option.client == client),
    };
    let at = now();
    let mut open = Vec::new();
    for (id, _) in gate::managed::entries(plan) {
        let row = store.account(id).map_err(store_failure)?;
        // A paused account takes no work.
        let Some(row) = row.filter(|row| row.account.limit_ceiling_percent != Some(0)) else {
            continue;
        };
        let client = row.account.client;
        let free = crate::accounts::moves::metered_refusal(&row).is_none();
        let unseen = !client.definition().capabilities.payer_shown
            && !(client == AccountClient::Antigravity && service.has_antigravity_models(&row))
            && !matches!(asker, Asker::Core);
        let taken = match asker {
            _ if unseen => false,
            _ if row.plan_may_take(at) => true,
            Asker::Person => false,
            Asker::Agent(works_on) => works_on.as_deref() == Some(id),
            Asker::Core => true,
        };
        if does(client) && taken && free {
            return Ok(None);
        }
        let by_name = row.account.payer() == Payer::Token && own != Some(id);
        if (crate::accounts::moves::unchecked(&row) || unseen && free) && !by_name {
            open.push((client, row.account.id));
        }
    }
    let usual = bound.or(usual);
    let at = (open.iter())
        .position(|(client, _)| Some(*client) == usual)
        .or_else(|| open.iter().position(|(client, _)| does(*client)));
    Ok(at.map(|at| open.swap_remove(at)))
}

/// The unchecked path may offer its full subscription only if no eligible account has room.
pub(super) fn refuse_ambiguous_full(
    service: &Service,
    store: &Store,
    (project, plan): (&str, &AccountPlan),
    (kind, bound): (Kind, Option<AccountClient>),
    selected: &str,
    gates: gate::Gates,
) -> Result<()> {
    if !gates.direct_press() && gates != gate::Gates::PressedByPlan {
        return Ok(());
    }
    let at = now();
    let project_id = Some(project);
    let Some(row) = store.account(selected).map_err(store_failure)? else {
        return Ok(());
    };
    let Some(refused) = gate::asked_refusal(service, store, &row, project_id, at, gates)
        .map_err(store_failure)?
        .filter(gate::has_limit_offer)
    else {
        return Ok(());
    };
    let policy = load(service, store)?;
    let options = policy.options(project, kind);
    let does = |client| match bound {
        Some(wanted) => wanted == client,
        None => options.iter().any(|option| option.client == client),
    };
    let mut another = None;
    let unknown = refused
        .details
        .contains_key(crate::accounts::unknown_limit::FIELD);
    let mut failure = if unknown {
        error(
            ErrorCode::NoAccount,
            "Choose an account to start with an unknown vendor limit",
            false,
            json!({"reason": gate::VENDOR_UNKNOWN}),
        )
    } else {
        error(
            ErrorCode::NoAccount,
            "Choose an account to start at its full limit",
            false,
            json!({"reason": "vendor_limit_reached"}),
        )
    };
    for (id, _) in gate::managed::entries(plan) {
        if id == selected {
            continue;
        }
        let Some(row) = store.account(id).map_err(store_failure)? else {
            continue;
        };
        if !does(row.account.client)
            || row.profile_retired
            || crate::accounts::unusable_reason(&row.account).is_some()
            || gate::refuse_held(store, id).is_err()
        {
            continue;
        }
        match gate::asked_refusal(service, store, &row, project_id, at, gates)
            .map_err(store_failure)?
        {
            Some(other) if another.is_none() && gate::has_limit_offer(&other) => {
                another = Some(other);
            }
            None => {
                failure.message = "Choose an eligible account for this start".into();
                failure.details.clear();
                return Err(failure);
            }
            _ => {}
        }
    }
    if let Some(other) = &another {
        gate::note_ambiguous_full(&mut failure, &refused, other);
        return Err(failure);
    }
    Ok(())
}

const CHARGE_CHECK: &str = "charge_check";

fn charge_check_value(account_id: &str) -> serde_json::Value {
    json!({ "account_id": account_id })
}

/// What a person's press has asked about limits and extra charges, and the one budget for all of it,
/// including any fallback after a refusal and every time the press chooses again.
#[derive(Default)]
pub(super) struct PressedCharges {
    wait: PressedWait,
    confirmed_payer: std::cell::RefCell<Option<route::ConfirmedPayer>>,
    codex_stop: crate::accounts::restore_proof::CodexStopRead,
    seen: BTreeSet<String>,
    read: BTreeMap<String, Option<String>>,
    agy: BTreeMap<String, std::result::Result<AntigravityReading, AntigravityRefusal>>,
}

impl PressedCharges {
    pub(super) fn read(&self, account: &str) -> bool {
        self.read.contains_key(account)
    }

    fn fresh(&self, account: &str) -> Option<&str> {
        self.read.get(account).and_then(Option::as_deref)
    }

    /// For the gates of a start. `account`: the one that this press has already asked.
    pub(super) fn check<'a>(&'a self, account: Option<&'a str>) -> gate::StartLimitCheck<'a> {
        gate::StartLimitCheck {
            account,
            fresh: None,
            wait: Some(&self.wait),
            codex_stop: Some(&self.codex_stop),
            ..gate::StartLimitCheck::default()
        }
    }

    pub(super) fn gate_read<'a>(&'a self, account: &'a str) -> gate::StartLimitCheck<'a> {
        gate::StartLimitCheck {
            fresh: self.fresh(account),
            ..self.check(self.read(account).then_some(account))
        }
    }

    pub(super) fn note_gate_read(&mut self, account: &str) {
        if let Some(answer) = self.wait.take_gate_read(account) {
            self.keep_limits(account.into(), answer);
        } else {
            self.seen.insert(account.into());
            self.read.entry(account.into()).or_default();
        }
    }

    fn may_ask(&self, account: &str) -> bool {
        !self.seen.contains(account) && !self.wait.is_spent()
    }

    pub(super) fn cold_antigravity(
        service: &Service,
        store: &Store,
        plan: &AccountPlan,
        client: Option<AccountClient>,
    ) -> Result<Vec<AccountRecord>> {
        if client.is_some_and(|client| client != AccountClient::Antigravity) {
            return Ok(Vec::new());
        }
        let mut candidates = Vec::new();
        for (id, _) in gate::managed::entries(plan) {
            if let Some(row) = store.account(id).map_err(store_failure)?
                && row.account.client == AccountClient::Antigravity
                && row.account.kind == AccountKind::Subscription
                && !service.has_antigravity_models(&row)
            {
                candidates.push(row);
            }
        }
        Ok(candidates)
    }

    pub(super) fn refresh_antigravity(&mut self, service: &Service, candidates: &[AccountRecord]) {
        for row in candidates {
            self.wait
                .with_time(|until| service.refresh_antigravity_for_start(row, until));
        }
    }

    pub(super) fn ask(&mut self, service: &Service, row: AccountRecord, cwd: &Path) -> Result<()> {
        let id = row.account.id.clone();
        self.seen.insert(id.clone());
        if charge_route_verified(service, row, cwd)? {
            self.read_limits(service, id);
        }
        Ok(())
    }

    fn antigravity_reading(
        &self,
        account: &str,
    ) -> std::result::Result<AntigravityReading, AntigravityRefusal> {
        if self.seen.contains(account) {
            self.agy
                .get(account)
                .cloned()
                .unwrap_or(Ok(AntigravityReading::UnansweredPress))
        } else {
            Ok(AntigravityReading::FreshUntil(self.wait.deadline()))
        }
    }

    fn read_limits(&mut self, service: &Service, account: String) {
        self.read_limits_after(service, account, None);
    }

    /// `stop`: an answer to a question from before it says nothing here.
    fn read_limits_after(&mut self, service: &Service, account: String, stop: Option<i64>) {
        let answer = self.wait.ask_with_proof(service, account.clone(), stop);
        self.keep_limits(account, answer);
    }

    fn keep_limits(&mut self, account: String, answer: PressedLimitAnswer) {
        self.seen.insert(account.clone());
        if let Some(proof) = answer.proof {
            self.agy.insert(
                account.clone(),
                Ok(AntigravityReading::Proof {
                    proof: Arc::new(proof),
                    until: Instant::now()
                        + Duration::from_millis(crate::accounts::claude_usage::PROOF_MS as u64),
                    preflight_sign_in: None,
                }),
            );
        } else {
            self.agy.remove(&account);
        }
        self.read.insert(account, answer.fresh);
    }

    pub(super) fn note_preflight(&mut self, account: &str, answer: &billing_route::LaunchAnswer) {
        self.seen.insert(account.into());
        self.read.insert(account.into(), answer.fresh.clone());
        self.agy.insert(account.into(), answer.reading.clone());
    }

    /// The all-accounts fallback already picked its account. Do not try the others in parallel.
    pub(super) fn unchecked_target(
        &self,
        service: &Service,
        store: &Store,
        project: &str,
        target: Option<&(AccountClient, String)>,
    ) -> Result<Option<AccountRecord>> {
        let Some((_, id)) = target.filter(|(_, id)| self.may_ask(id)) else {
            return Ok(None);
        };
        let Some(row) = store.account(id).map_err(store_failure)? else {
            return Ok(None);
        };
        Ok(charge_read_gates(service, store, &row, project)?
            .filter(|unknown| *unknown || stale_for_press(service, &row))
            .map(|_| row))
    }
}

#[cfg(test)]
mod preflight_tests {
    use super::*;

    #[test]
    fn a_preflight_result_belongs_only_to_the_account_that_was_asked() {
        let mut pressed = PressedCharges::default();
        let refused = billing_route::LaunchAnswer {
            version: None,
            fresh: None,
            reading: Err(AntigravityRefusal::ExtraCharges),
            unanswered: false,
        };
        pressed.note_preflight("asked", &refused);

        assert!(!pressed.may_ask("asked"));
        assert!(matches!(
            pressed.antigravity_reading("asked"),
            Err(AntigravityRefusal::ExtraCharges)
        ));
        assert!(pressed.may_ask("other"));
        assert!(matches!(
            pressed.antigravity_reading("other"),
            Ok(AntigravityReading::FreshUntil(_))
        ));
    }
}

/// Check the payer as if the charge answer were no, without asking the client.
fn charge_route_verified(service: &Service, mut row: AccountRecord, cwd: &Path) -> Result<bool> {
    let client = row.account.client;
    row.account.overage = AccountOverage::None;
    let env = billing_environment(service, client)?;
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: client == AccountClient::Codex,
    };
    Ok(service.move_billing_verified(&row, cwd, billing))
}

/// An unknown gate may be settled by the same read. A known refusal cannot.
pub(super) fn charge_read_gates(
    service: &Service,
    store: &Store,
    row: &AccountRecord,
    project: &str,
) -> Result<Option<bool>> {
    let account = &row.account;
    if account.kind != AccountKind::Subscription
        || account.sign_in.state != SignInState::SignedIn
        || account.payer() != Payer::Plan
        || account
            .client
            .definition()
            .capabilities
            .limit_probe
            .is_none()
        || service.accounts.proofs.names_a_key(row)
        || service.signed_in_by_token(row)
        || account.extra_charges.as_ref().is_some_and(|answer| {
            account.overage == AccountOverage::Possible
                && answer.source == Some(ExtraChargeSource::Person)
        })
        || gate::refuse_held(store, &account.id).is_err()
    {
        return Ok(None);
    }
    let checks = gate::checks(
        store,
        row,
        Some(project),
        now(),
        service.accounts.limits.fresh_ms,
    )
    .map_err(store_failure)?;
    let mut unknown = false;
    for reason in checks.iter().filter_map(gate::Check::reason) {
        if !unread_gate(reason) {
            return Ok(None);
        }
        unknown = true;
    }
    Ok(Some(unknown))
}

/// A read can fill in missing or expired evidence. An old program yes stays in force until the
/// program gives a new answer.
fn stale_for_press(service: &Service, row: &AccountRecord) -> bool {
    let account = &row.account;
    let charges_due = service.extra_charges_need_reading(row);
    if account.overage == AccountOverage::Possible {
        return charges_due
            && account.extra_charges.as_ref().is_some_and(|answer| {
                answer
                    .source
                    .is_some_and(|source| source != ExtraChargeSource::Person)
                    && answer.last_known.is_some()
            });
    }
    let limits_due = account
        .limits
        .as_ref()
        .and_then(|one| one.age_ms(now()))
        .is_none_or(|age| age > service.accounts.limits.fresh_ms);
    limits_due
        || charges_due
            && (account.overage == AccountOverage::Unknown
                || row.charges.last_known_extra_charges().is_some())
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
    models: Vec<ModelSupport>,
    blocker: Option<&'static str>,
    pending_version: bool,
    named_codex_key: bool,
}

struct ModelSupport {
    id: String,
    efforts: Vec<Effort>,
}

struct Criteria {
    plan: EffectiveAccountPlan,
    request: pick::Request,
    inputs: Inputs,
    models: Vec<AccountModels>,
    claude_catalogues: BTreeMap<String, Vec<AccountModelOption>>,
    excluded: BTreeSet<String>,
    proven: Option<Proven>,
    /// Accounts that nobody can ask and that this choice judges so (`Snapshot::waive`).
    unasked: Vec<Proven>,
    /// The account that the agent works on which starts another one in a project on all accounts,
    /// where the token of a subscription pays. The token pays for the asking agent already, so the
    /// start may go there when no other account takes it (`or_own_token`).
    own_token: Option<String>,
    /// The account whose client named the plan for this very start, over a stored token.
    named_plan: Option<NamedPlan>,
    /// This choice came to that point.
    token_admitted: bool,
    /// Accounts that a person's press has asked after a stop at their limit and that showed no room
    /// (`gate::unanswered_stop`).
    unanswered: BTreeSet<String>,
}

/// An account that nobody can ask and whose reset is proven by time, for the one choice that
/// follows that proof (recovery.md, "Limits and resets").
struct Proven {
    account: String,
    /// When its stored reading was taken. A newer one says what holds, and then this is not used.
    read_at: Option<String>,
    /// That reading as it stands after the reset. It is never stored.
    reading: Option<AccountLimitReading>,
    /// Whether it differs from the stored one by that reset.
    past_reset: bool,
}

impl Proven {
    fn of(service: &Service, store: &Store, account: String) -> Result<Option<Self>> {
        let Some(row) = store.account(&account).map_err(store_failure)? else {
            return Ok(None);
        };
        let after = duty::as_after_reset(&service.accounts.limits, &row, now());
        Ok(Some(Self {
            account,
            read_at: row.account.limits.map(|reading| reading.read_at),
            reading: after.account.limits,
            past_reset: true,
        }))
    }

    /// The record as a start that somebody asked for judges an account that nobody can ask.
    /// `at` is the time of the choice that uses it: a reading dated after that is not fresh.
    fn unasked(service: &Service, row: AccountRecord, at: i64) -> Self {
        let judged = gate::judged(&service.accounts.limits, &row, at);
        Self {
            account: row.account.id.clone(),
            past_reset: duty::reset_passed(&row, at),
            read_at: row.account.limits.map(|reading| reading.read_at),
            reading: judged.account.limits,
        }
    }

    /// The stored record with that reading, unless a newer one came since.
    fn over(&self, mut row: AccountRecord) -> AccountRecord {
        if row.account.limits.as_ref().map(|reading| &reading.read_at) == self.read_at.as_ref() {
            row.account.limits.clone_from(&self.reading);
        }
        row
    }

    /// Nobody has read the account since that reset: the choice history shows it without a number.
    fn unnumbered(&self, decision: &mut Decision) {
        let account = Some(self.account.as_str());
        for row in &mut decision.candidates {
            if row.account_id.as_deref() == account {
                row.windows.clear();
                row.read_at = None;
                row.gates.clear();
                row.pace.clear();
                row.reserve = None;
                row.week_spare = None;
            }
        }
    }
}

pub(super) struct Pick {
    /// The selected account was asked within the person's launch budget.
    pub(super) charge_read: bool,
    pub(super) selected: Selection,
    criteria: Criteria,
    policy: pick::Revision,
    made: Made,
    agy: Option<std::result::Result<AntigravityReading, AntigravityRefusal>>,
}

impl Criteria {
    fn decide(&self, policy: &pick::ActivePolicy, snapshot: &Snapshot) -> Decision {
        pick::evaluate_with_account_check(
            policy,
            &self.request,
            snapshot,
            &self.claude_catalogues,
            &|candidate| self.account_blocker(candidate),
        )
    }

    fn account_blocker(&self, candidate: &Candidate) -> Option<&'static str> {
        self.account_model_blocker(
            candidate.account_id.as_deref()?,
            &candidate.tuple,
            candidate.launch_effort,
        )
    }

    fn account_model_blocker(
        &self,
        id: &str,
        tuple: &pick::Tuple,
        effort: Option<Effort>,
    ) -> Option<&'static str> {
        if self.excluded.contains(id) {
            return Some(EXCLUDED);
        }
        let account = self.models.iter().find(|account| account.id == id)?;
        if let Some(reason) = account.blocker {
            return Some(reason);
        }
        let Some(model) = account.models.iter().find(|model| model.id == tuple.model) else {
            return Some("account_model_unavailable");
        };
        if let Some(level) = effort
            && !model.efforts.contains(&level)
        {
            return Some("account_effort_unavailable");
        }
        None
    }

    /// The inputs at this moment, with the holds and the overloaded models in force: one that
    /// came or ended since the accounts were read counts at every later check.
    fn inputs_now(&self, store: &Store) -> Result<Inputs> {
        let at = now();
        Ok(Inputs {
            at,
            holds: Hold::in_force(store, at).map_err(crate::store::dispatch_journal::at!())?,
            capacity_blocks: CapacityBlock::in_force(store, at)
                .map_err(crate::store::dispatch_journal::at!())?,
            ..self.inputs.clone()
        })
    }

    /// How a start on this account passes the gates.
    fn gates(&self, account: &str, gates: gate::Gates) -> gate::Gates {
        if gates == gate::Gates::Asked && self.admitted_token() == Some(account) {
            gate::Gates::AskedOnOwn
        } else {
            gates.without_full_confirmation()
        }
    }

    fn admitted_token(&self) -> Option<&str> {
        self.own_token.as_deref().filter(|_| self.token_admitted)
    }

    /// Let the token of a subscription without extra charges pay on the account of `own_token`. The
    /// client itself says right before the start who pays (`check_unpressed`).
    fn admit_own_token(&self, store: &Store, snapshot: &mut Snapshot) -> Result<()> {
        let Some(id) = self.admitted_token() else {
            return Ok(());
        };
        let Some(row) = store.account(id).map_err(store_failure)? else {
            return Ok(());
        };
        if row.account.payer() == Payer::Token
            && !row.account.is_metered()
            && let Some(account) = snapshot.accounts.iter_mut().find(|one| one.id == *id)
            && account.unavailable == Some("billing_unverified")
        {
            account.unavailable = None;
        }
        Ok(())
    }

    fn waive(&self, store: &Store, snapshot: &mut Snapshot, draft: bool) -> Result<()> {
        let mut rows = Vec::new();
        for one in &self.unasked {
            if let Some(row) = store.account(&one.account).map_err(store_failure)? {
                rows.push(one.over(row));
            }
        }
        if rows.is_empty() {
            return Ok(());
        }
        let plan = (&self.plan, self.request.project_id.as_str());
        snapshot
            .waive(store, plan, rows, draft)
            .map_err(store_failure)
    }

    /// Say in a refused start which account a person can choose by hand: the first of the plan that
    /// starts for them once it is named, and that no start takes by itself. An agent hears who can
    /// start there, and that its own start on it is asked of the person where it is.
    fn name_by_hand(
        &self,
        service: &Service,
        store: &Store,
        asker: &Asker,
        failure: &mut super::Failure,
    ) -> Result<()> {
        if *asker == Asker::Core || self.plan.plan.accounts.is_none() {
            return Ok(());
        }
        let (client, at) = (self.request.chosen_client(), now());
        let project = Some(self.request.project_id.as_str());
        for (id, _) in gate::managed::entries(&self.plan.plan) {
            let Some(row) = store.account(id).map_err(store_failure)? else {
                continue;
            };
            let signed_in = row.account.sign_in.state == SignInState::SignedIn;
            if self.excluded.contains(id)
                || !signed_in
                || row.plan_may_take(at)
                || row.account.has_no_plan()
                || client.is_some_and(|client| client != row.account.client)
                || gate::refuse_held(store, id).is_err()
            {
                continue;
            }
            let refused =
                gate::asked_refusal(service, store, &row, project, at, gate::Gates::Pressed);
            if refused.map_err(store_failure)?.is_none() {
                failure.details.insert("by_hand".into(), json!(id));
                let label = &row.account.label;
                let way = if *asker == Asker::Person {
                    format!("\"{label}\" starts only when you choose it yourself.")
                } else if crate::control::consent::launch_reasons(
                    store,
                    &self.request.project_id,
                    &row,
                )?
                .is_empty()
                {
                    format!("A person can start an agent on \"{label}\".")
                } else {
                    format!(
                        "A person can start an agent on \"{label}\". If you name this account \
                         yourself, adehq asks the person first."
                    )
                };
                let refused = failure.message.trim_end_matches('.');
                failure.message = format!("{refused}. {way}");
                break;
            }
        }
        Ok(())
    }

    /// Offer one eligible account held only by its vendor limit. Ask it first where possible.
    fn offer_limit_account(
        &self,
        service: &Service,
        store: &Store,
        decision: &Decision,
        failure: &mut super::Failure,
        (gates, pressed): (gate::Gates, Option<&PressedCharges>),
    ) -> Result<Option<String>> {
        if failure.details.contains_key("by_hand") {
            return Ok(None);
        }
        let mut seen = BTreeSet::new();
        let mut offers = Vec::new();
        let project = Some(self.request.project_id.as_str());
        let at = now();
        for item in &decision.candidates {
            let Some(id) = &item.account_id else {
                continue;
            };
            if item.blockers.is_empty()
                || item.blockers.iter().any(|blocker| {
                    !matches!(
                        blocker.reason,
                        "vendor_limit_reached"
                            | "vendor_limit_unknown"
                            | "limits_unknown"
                            | "no_room"
                            | "metered"
                    )
                })
                || !seen.insert(id)
            {
                continue;
            }
            let Some(row) = store.account(id).map_err(store_failure)? else {
                continue;
            };
            let refusal = gate::asked_refusal(service, store, &row, project, at, gates)
                .map_err(store_failure)?;
            let Some(mut refusal) = refusal else {
                return Ok(None);
            };
            if gate::has_limit_offer(&refusal) {
                let fresh = pressed.and_then(|pressed| pressed.fresh(id));
                gate::mark_full_offer_fresh(&mut refusal, fresh);
                offers.push((row, refusal));
            }
        }
        if let Some((row, _)) = offers.iter().find(|(row, refusal)| {
            refusal
                .details
                .contains_key(crate::accounts::unknown_limit::FIELD)
                && pressed.is_some_and(|press| press.may_ask(&row.account.id))
        }) {
            return Ok(Some(row.account.id.clone()));
        }
        match offers.as_slice() {
            [] => {}
            [(row, offer)] => {
                if pressed.is_some_and(|pressed| pressed.may_ask(&row.account.id))
                    && gate::refresh_full_before_press(service, row, at)
                {
                    return Ok(Some(row.account.id.clone()));
                }
                gate::copy_full_offer(failure, row.account.client, offer);
            }
            [(_, first), (_, second), ..] => gate::note_ambiguous_full(failure, first, second),
        }
        Ok(None)
    }

    /// A start that somebody asked for and that no account with known room takes goes to the first
    /// account in the plan's order that nobody can ask and that passes its other gates
    /// (accounts.md 4.4). When none does, the refusal is the one those accounts give so.
    ///
    /// So it does on an account that has given no number yet (`Service::never_numbered`), where
    /// `asker` may take one: `prepare` has asked its client by then.
    fn or_unasked(
        &mut self,
        service: &Service,
        store: &Store,
        asker: &Asker,
        (refused, at): (Decision, i64),
        mut evaluate: impl FnMut(&Self) -> Result<Decision>,
    ) -> Result<Decision> {
        let mut unasked = Vec::new();
        for (id, _) in gate::managed::entries(&self.plan.plan) {
            if self.excluded.contains(id) {
                continue;
            }
            let Some(row) = store.account(id).map_err(store_failure)? else {
                continue;
            };
            if duty::cannot_be_asked(&row)
                || self.plan.plan.accounts.is_some()
                    && asker.may_take_unread(id)
                    && service
                        .never_numbered(store, &row, at, self.gates(id, gate::Gates::Asked))
                        .map_err(store_failure)?
            {
                unasked.push(row);
            }
        }
        if unasked.is_empty() {
            return Ok(refused);
        }
        for row in &unasked {
            self.unasked = vec![Proven::unasked(service, row.clone(), at)];
            let tried = evaluate(self)?;
            if matches!(tried.outcome, pick::Outcome::Selected(_)) {
                return Ok(tried);
            }
        }
        let all = unasked.into_iter();
        self.unasked = all.map(|row| Proven::unasked(service, row, at)).collect();
        evaluate(self)
    }

    /// A start that found no account goes to the asking agent's own one, where a token pays. When it
    /// cannot start there either, the refusal stays the one without it.
    fn or_own_token(
        &mut self,
        service: &Service,
        store: &Store,
        asker: &Asker,
        (refused, at): (Decision, i64),
        mut evaluate: impl FnMut(&Self) -> Result<Decision>,
    ) -> Result<Decision> {
        if self.own_token.is_none() {
            return Ok(refused);
        }
        let unasked = std::mem::take(&mut self.unasked);
        self.token_admitted = true;
        let mut tried = evaluate(self)?;
        if matches!(tried.outcome, pick::Outcome::Refused { .. }) {
            tried = self.or_unasked(service, store, asker, (tried, at), &mut evaluate)?;
        }
        if matches!(tried.outcome, pick::Outcome::Selected(_)) {
            return Ok(tried);
        }
        self.token_admitted = false;
        self.unasked = unasked;
        Ok(refused)
    }

    fn prefer_named_codex_keys(&self, snapshot: &mut Snapshot) {
        for account in &mut snapshot.accounts {
            if account.unavailable == Some("metered")
                && self
                    .models
                    .iter()
                    .any(|row| row.id == account.id && row.named_codex_key)
            {
                account.unavailable = Some("billing_unverified");
            }
        }
    }

    /// The decision by a list that is not the project's saved one.
    fn drafted(
        &self,
        store: &Store,
        policy: &pick::ActivePolicy,
        inputs: Inputs,
    ) -> Result<Decision> {
        let mut snapshot = Snapshot::for_draft(store, inputs, &self.plan).map_err(store_failure)?;
        self.waive(store, &mut snapshot, true)?;
        self.prefer_named_codex_keys(&mut snapshot);
        Ok(self.decide(policy, &snapshot))
    }

    fn evaluate(
        &self,
        store: &Store,
        policy: &pick::ActivePolicy,
        mut inputs: Inputs,
        admitted_at: Option<i64>,
        own_account: Option<&str>,
    ) -> Result<Decision> {
        if let Some(id) = self.admitted_token() {
            inputs.billing_verified.insert(id.to_owned());
        }
        let (at, fresh_ms) = (inputs.at, inputs.fresh_ms);
        let mut snapshot =
            Snapshot::read(store, inputs).map_err(crate::store::dispatch_journal::at!())?;
        if let Some(proven) = &self.proven
            && let Some(account) = snapshot
                .accounts
                .iter_mut()
                .find(|row| row.id == proven.account)
            && let Some(mut row) = store
                .account(&proven.account)
                .map_err(crate::store::dispatch_journal::at!())?
            && row.account.limits.as_ref().map(|reading| &reading.read_at)
                == proven.read_at.as_ref()
        {
            row.account.limits.clone_from(&proven.reading);
            let project = Some(self.request.project_id.as_str());
            account.gates = gate::checks(store, &row, project, at, fresh_ms)
                .map_err(crate::store::dispatch_journal::at!())?
                .into_iter()
                .map(|check| AccountPlanGate {
                    kind: check.kind,
                    limit_percent: Some(check.limit),
                    gate: check.gate,
                    vendor_percent: None,
                })
                .collect();
            account.reading = row.account.limits;
        }
        self.waive(store, &mut snapshot, false)?;
        for account in &mut snapshot.accounts {
            if self.unanswered.contains(&account.id)
                && !(account.gates.iter()).any(|item| {
                    item.kind == gate::GateKind::VendorLimit
                        && item.gate.state == LimitGateState::At
                })
            {
                (account.gates).retain(|item| item.kind != gate::GateKind::VendorLimit);
                account.gates.push(gate::unanswered());
            }
        }
        self.admit_own_token(store, &mut snapshot)?;
        self.admit_named_plan(store, &mut snapshot)?;
        self.prefer_named_codex_keys(&mut snapshot);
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
        Ok(self.decide(policy, &snapshot))
    }
}

impl Pick {
    pub(super) fn return_skip(&self, account: &str) -> Option<AccountMoveSkip> {
        let candidates: Vec<_> = self
            .made
            .decision
            .candidates
            .iter()
            .filter(|row| row.account_id.as_deref() == Some(account) && !row.eligible())
            .map(|row| candidate_details(row, None))
            .collect();
        let mut skips = Vec::new();
        skips_from_candidates(&candidates, &BTreeSet::new(), &BTreeSet::new(), &mut skips);
        skips.into_iter().next()
    }

    pub(super) fn plan(&self) -> &EffectiveAccountPlan {
        &self.criteria.plan
    }

    /// Whether the client of the chosen account has just named the plan for this start
    /// (`TokenQuestion`), so that nobody asks it again.
    pub(super) fn on_named_plan(&self) -> bool {
        let named = self.criteria.named_plan.as_ref();
        named.is_some_and(|named| named.is_on(&self.selected.account_id))
    }

    /// Whether the start goes to the asking agent's own account on a token.
    fn on_own_token(&self) -> bool {
        self.criteria.admitted_token() == Some(self.selected.account_id.as_str())
    }

    /// How the start on the chosen account passes the gates.
    pub(super) fn gates(&self, gates: gate::Gates) -> gate::Gates {
        self.criteria.gates(&self.selected.account_id, gates)
    }

    pub(super) fn exclude_selected(&self) -> BTreeSet<String> {
        let mut excluded = self.criteria.excluded.clone();
        excluded.insert(self.selected.account_id.clone());
        excluded
    }

    /// Keep to this account at every later check: a form showed it, so another one that gets
    /// room meanwhile does not replace it.
    fn only(mut self) -> Self {
        self.criteria.excluded = others(&self.criteria.plan, &self.selected.account_id);
        self
    }

    pub(super) fn apply(&self, role: &mut AdapterRole) {
        role.client = self.selected.tuple.client;
        role.model = Some(self.selected.tuple.model.clone());
        role.effort = self
            .selected
            .launch_effort
            .map(|effort| effort.name().into());
    }

    /// Before the admission. A new session whose model was overloaded since the choice chooses
    /// again, as after a new hold (`held_since_choice`).
    pub(super) fn recheck(
        &self,
        service: &Service,
        store: &Store,
        admitted_at: Option<i64>,
    ) -> Result<AccountRecord> {
        let inputs = self.criteria.inputs_now(store)?;
        self.check(service, store, admitted_at, inputs)
    }

    /// After the admission. A model overloaded since the choice no longer counts, unlike a hold:
    /// at worst one turn fails (pick.md, "An overloaded model"). What was overloaded at the
    /// choice stays so, or its end would give the start another model.
    pub(super) fn recheck_admitted(
        &self,
        service: &Service,
        store: &Store,
        admitted_at: Option<i64>,
    ) -> Result<AccountRecord> {
        let mut inputs = self.criteria.inputs_now(store)?;
        inputs
            .capacity_blocks
            .clone_from(&self.criteria.inputs.capacity_blocks);
        for block in &mut inputs.capacity_blocks {
            block.at = inputs.at;
        }
        self.check(service, store, admitted_at, inputs)
    }

    fn check(
        &self,
        service: &Service,
        store: &Store,
        admitted_at: Option<i64>,
        inputs: Inputs,
    ) -> Result<AccountRecord> {
        let project = &self.criteria.request.project_id;
        if !still_saved(store, project, &self.criteria.plan)? {
            return Err(changed());
        }
        let policy = load(service, store)?;
        if policy.revision() != &self.policy {
            return Err(changed());
        }
        if let Some(hold) = Hold::on(store, &self.selected.account_id, now())
            .map_err(crate::store::dispatch_journal::at!())?
        {
            return Err(held_after_choice(&hold));
        }
        if let Some(named) = (self.criteria.named_plan.as_ref()).filter(|_| self.on_named_plan()) {
            named.still_stands(service, store)?;
        }
        let decision = self.criteria.evaluate(
            store,
            &policy,
            inputs,
            admitted_at,
            Some(&self.selected.account_id),
        )?;
        let overloaded = self.overloaded(&decision);
        match decision.outcome {
            pick::Outcome::Selected(selection) if selection == self.selected => store
                .account(&selection.account_id)
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(changed),
            _ if overloaded.is_some() => Err(overloaded_after_choice(overloaded)),
            pick::Outcome::Selected(_) => Err(changed()),
            pick::Outcome::Refused { .. } => Err(no_room(
                &decision,
                self.criteria.request.chosen_client(),
                None,
            )),
        }
    }

    /// The end of the block that a later decision found on the chosen model.
    fn overloaded(&self, decision: &Decision) -> Option<i64> {
        let chosen = &self.selected;
        let mut rows = decision.candidates.iter();
        let row = rows.find(|row| {
            row.account_id.as_ref() == Some(&chosen.account_id)
                && row.tuple.client == chosen.tuple.client
                && row.tuple.model == chosen.tuple.model
                && row.effort == chosen.tuple.effort
        })?;
        row.blockers.iter().find_map(|blocker| match blocker.lifts {
            pick::Lifts::At(until) if blocker.reason == OVERLOADED => Some(until),
            _ => None,
        })
    }

    pub(super) fn pin(
        &self,
        service: &Service,
        account: &AccountRecord,
        launch: &mut crate::claude::LaunchPlan,
    ) -> Result<()> {
        if account.account.client == AccountClient::Antigravity {
            let reading = self
                .agy
                .as_ref()
                .map(std::result::Result::as_ref)
                .transpose()
                .map_err(|cause| cause.error(&account.account.id))?;
            return billing_route::pin_antigravity_subscription(service, account, launch, reading)
                .map_err(|cause| cause.error(&account.account.id));
        }
        let previous = launch.generation.previous.clone();
        let codex = self.codex_billing(service, account, previous.as_ref())?;
        if pin_plan_billing_route(service, account, launch, codex, self.on_own_token()) {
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
        previous: Option<&AdapterSession>,
    ) -> Result<()> {
        let codex = self.codex_billing(service, row, previous)?;
        let verified = service.prepare_plan_billing(
            row,
            &spec.cwd,
            &mut spec.env.clone(),
            codex,
            self.on_own_token(),
        );
        if verified {
            Ok(())
        } else {
            Err(billing_unverified(&self.selected.account_id))
        }
    }

    fn codex_billing<'a>(
        &self,
        service: &Service,
        account: &AccountRecord,
        previous: Option<&'a AdapterSession>,
    ) -> Result<CodexBilling<'a>> {
        let Some(previous) = previous.filter(|_| account.account.client == AccountClient::Codex)
        else {
            return Ok(CodexBilling::New);
        };
        let id = previous
            .id
            .as_deref()
            .ok_or_else(|| billing_unverified(&account.account.id))?;
        if self.selected.session == pick::SessionUse::Move {
            return Ok(CodexBilling::Move {
                openai: crate::accounts::billing_route::codex_saved_openai(service, id),
            });
        }
        service.codex_resume_billing(account, id, false)
    }
}

/// The plan's accounts without this one.
fn others(plan: &EffectiveAccountPlan, account: &str) -> BTreeSet<String> {
    crate::accounts::gate::managed::entries(&plan.plan)
        .map(|(id, _)| id)
        .filter(|id| *id != account)
        .map(str::to_owned)
        .collect()
}

pub(super) fn new_start(project_id: &str, kind: Kind, unbound: bool) -> pick::Request {
    pick::Request {
        project_id: project_id.into(),
        kind,
        risk: None,
        needs: BTreeSet::new(),
        image_attachments: false,
        intent: pick::Intent::New {
            unbound_worker: unbound && kind != Kind::Standing,
        },
        purpose: pick::Purpose::Start,
        limit_stops: Vec::new(),
    }
}

/// What a request asks of a new session.
#[derive(Clone, Copy)]
pub(super) struct Asks<'a> {
    pub(super) client: AccountClient,
    /// Somebody chose the client. Without it only a named model belongs to that client.
    pub(super) client_chosen: bool,
    pub(super) model: Option<&'a str>,
    pub(super) effort: Option<Effort>,
}

impl Asks<'_> {
    /// Nothing is named, and the plan chooses within the client that was chosen before, if any.
    pub(super) fn within(chosen: Option<AccountClient>) -> Self {
        Self {
            client: chosen.unwrap_or(AccountClient::ClaudeCode),
            client_chosen: chosen.is_some(),
            model: None,
            effort: None,
        }
    }
}

/// A new session on what the request asks for: the plan picks the account for it, and what is not
/// named goes by the kind's table.
pub(super) fn named_start(
    project_id: &str,
    kind: Kind,
    unbound: bool,
    asks: Asks<'_>,
) -> pick::Request {
    let start = new_start(project_id, kind, unbound);
    if asks.model.is_none() && asks.effort.is_none() && !asks.client_chosen {
        return start;
    }
    pick::Request {
        intent: pick::Intent::Named(pick::Named {
            client: asks.client,
            client_chosen: asks.client_chosen,
            model: asks.model.map(str::to_owned),
            effort: asks.effort,
            unbound_worker: unbound && kind != Kind::Standing,
        }),
        ..start
    }
}

/// The effort a new session asks for: the named one, or with a named model the one saved with the
/// role for the same client.
pub(super) fn asked_effort(
    role: &AdapterRole,
    client: AccountClient,
    model: Option<&str>,
    named: Option<&str>,
) -> Result<Option<Effort>> {
    if let Some(named) = named {
        let level = Effort::level(named);
        return level
            .map(Some)
            .ok_or_else(|| super::invalid("/args/effort"));
    }
    let saved = (role.effort.as_deref()).filter(|_| model.is_some() && client == role.client);
    Ok(saved.and_then(Effort::level))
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
    for task_id in store
        .task_open_for_role(&role.id)
        .map_err(crate::store::dispatch_journal::at!())?
    {
        for assignment in store
            .task_assignments(&task_id)
            .map_err(crate::store::dispatch_journal::at!())?
        {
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
                    .map_err(crate::store::dispatch_journal::at!())?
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
                    review_part: None,
                    continuing: true,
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

/// What a limit asks the plan for the agent that it holds on an account: a permitted account with
/// room under the move bound and a known payer. The stop at a gate and the look before a stop at
/// the start bound build the question here, so both ask the same.
pub(super) struct AtLimit {
    /// Accounts that wait for a person's word, which no choice of adehq's own takes.
    pub(super) trust_pending: BTreeSet<String>,
    pub(super) review: Option<pick::ReviewInput>,
    pub(super) request: pick::Request,
    pub(super) asked: Asked,
    kind: Kind,
}

pub(super) fn at_limit(
    service: &Service,
    db: &SharedStore,
    plan: &EffectiveAccountPlan,
    role: &AdapterRole,
    client: AccountClient,
    from: &str,
) -> Result<AtLimit> {
    let trust_pending = needing_person(service, db, plan)?.into_iter().collect();
    let (kind, review) = active_route(db, role)?;
    let store = db.lock().expect("store poisoned");
    let mut request = successor(&store, role, kind, from)?;
    if plan.source == AccountPlanSource::Legacy
        && let pick::Intent::Successor(successor) = &mut request.intent
    {
        successor.client = Some(client);
    }
    let asked = Asked::core(&store, role)?;
    Ok(AtLimit {
        trust_pending,
        review,
        request,
        asked,
        kind,
    })
}

impl AtLimit {
    /// Only accounts of this client are looked at: a conversation that is resumed stays with the
    /// client that holds it, whatever the plan ranks first. That holds for a role without a saved
    /// model too, whose request goes by the kind's table.
    pub(super) fn of_client(mut self, role: &AdapterRole, client: AccountClient) -> Self {
        self.request = within_client(self.request, role, self.kind, client);
        self
    }

    /// The plan's first choice, with nothing stopped and nothing moved.
    pub(super) fn look(
        self,
        service: &Service,
        db: &SharedStore,
        plan: EffectiveAccountPlan,
        cwd: &Path,
        from: &str,
    ) -> Result<Pick> {
        let mut excluded = self.trust_pending;
        excluded.insert(from.to_owned());
        let mut billing = MoveBilling::new();
        choose(
            service,
            db,
            plan,
            self.request,
            self.review,
            cwd,
            (excluded, Some(self.asked), &mut billing),
        )
    }
}

/// The plan's accounts an unattended change of account passes over: the new session would stop at
/// Codex's question, or run unseen, with nobody there.
pub(super) fn needing_person(
    service: &Service,
    db: &SharedStore,
    plan: &EffectiveAccountPlan,
) -> Result<Vec<String>> {
    let mut accounts = Vec::new();
    {
        let store = db.lock().expect("store poisoned");
        for (id, _) in crate::accounts::gate::managed::entries(&plan.plan) {
            accounts.extend(
                store
                    .account(id)
                    .map_err(crate::store::dispatch_journal::at!())?,
            );
        }
    }
    accounts.retain(|row| service.codex_needs_person(row));
    Ok(accounts.into_iter().map(|row| row.account.id).collect())
}

pub(super) use crate::store::MoveBilling;

/// Accounts of the programs the chooser ranked, including accounts it left out on a retry.
pub(super) fn ranked_spares(
    plan: &AccountPlan,
    source: &str,
    error: &super::Failure,
) -> Option<Vec<String>> {
    if error
        .details
        .get("reason")
        .and_then(serde_json::Value::as_str)
        != Some(pick::NO_ELIGIBLE_OPTION)
    {
        return None;
    }
    let clients = error
        .details
        .get("candidates")?
        .as_array()?
        .iter()
        .map(|row| serde_json::from_value::<AccountClient>(row["client"].clone()).ok())
        .collect::<Option<BTreeSet<_>>>()?;
    if clients.is_empty() {
        return None;
    }
    let primary = plan
        .allowed
        .iter()
        .map(|row| (&row.account.account_id, row.account.client));
    let overflow = plan
        .overflow
        .iter()
        .map(|row| (&row.account_id, row.client));
    Some(
        primary
            .chain(overflow)
            .filter_map(|(id, client)| {
                (id != source && client.is_some_and(|client| clients.contains(&client)))
                    .then_some(id.clone())
            })
            .collect(),
    )
}

/// `waited`: the accounts whose kept reserve has just ended, which this try is for.
pub(super) fn move_skips(
    error: &super::Failure,
    excluded: &BTreeSet<String>,
    waited: &BTreeSet<String>,
    skipped: &mut Vec<AccountMoveSkip>,
) {
    let Some(items) = error
        .details
        .get("candidates")
        .and_then(serde_json::Value::as_array)
    else {
        return;
    };
    skips_from_candidates(items, excluded, waited, skipped);
}

fn skips_from_candidates(
    items: &[serde_json::Value],
    excluded: &BTreeSet<String>,
    waited: &BTreeSet<String>,
    skipped: &mut Vec<AccountMoveSkip>,
) {
    let mut seen = excluded.clone();
    for item in items {
        let Some(id) = item["account_id"]
            .as_str()
            .filter(|id| seen.insert((*id).into()))
        else {
            continue;
        };
        // The hold is the reason where nothing else stands in the way of some model, or only its
        // overload does.
        if let Some(held) = items.iter().find(|item| {
            item["account_id"] == id
                && (item["reasons"] == json!([HELD])
                    || item["reasons"] == json!([HELD, OVERLOADED]))
        }) {
            skipped.push(AccountMoveSkip {
                account_id: id.into(),
                reason: MoveSkipReason::AccountHeld,
                until: held["until"].as_str().map(str::to_owned),
                unanswered: None,
                asked: None,
                client_version: None,
                unread_since: None,
            });
            continue;
        }
        let overloaded = free_at(items, id, |reason| reason == OVERLOADED)
            .map(|until| (MoveSkipReason::ModelOverloaded, until));
        let passing =
            overloaded.or_else(|| Some((MoveSkipReason::Slowed, free_at(items, id, passes)?)));
        if let Some((reason, until)) = passing {
            skipped.push(AccountMoveSkip {
                account_id: id.into(),
                reason,
                until,
                unanswered: None,
                asked: None,
                client_version: None,
                unread_since: None,
            });
            continue;
        }
        // An account that gave no new numbers has its last reading, which can be older than the
        // reset. Nobody knows yet that the account is still closed to the agent.
        if waited.contains(id) && free_at(items, id, passes_or_unread).is_some() {
            skipped.push(AccountMoveSkip {
                account_id: id.into(),
                reason: MoveSkipReason::ReadingUnknown,
                until: Some(crate::supervisor::timestamp(next_try())),
                unanswered: None,
                asked: None,
                client_version: None,
                unread_since: None,
            });
            continue;
        }
        let first = item["reasons"]
            .as_array()
            .and_then(|reasons| {
                (reasons.iter()).find(|reason| *reason != HELD && *reason != OVERLOADED)
            })
            .and_then(serde_json::Value::as_str);
        let reason = match first {
            Some("metered") => MoveSkipReason::Metered,
            Some("home_missing" | "home_changed") => MoveSkipReason::Home,
            Some("signed_out" | "expired") => MoveSkipReason::SignedOut,
            Some("billing_unverified") => MoveSkipReason::BillingRouteUnknown,
            Some(
                "vendor_limit_reached"
                | "share_reached"
                | "ceiling_reached"
                | "overflow_maximum_exceeded"
                | "project_threshold_reached",
            ) => MoveSkipReason::ReadingFull,
            Some(
                "vendor_limit_unknown"
                | "share_unknown"
                | "ceiling_unknown"
                | "overflow_maximum_unknown",
            ) => MoveSkipReason::ReadingUnknown,
            _ => MoveSkipReason::Unavailable,
        };
        skipped.push(AccountMoveSkip {
            account_id: id.into(),
            reason,
            until: None,
            unanswered: None,
            asked: None,
            client_version: None,
            unread_since: None,
        });
    }
}

/// The plan calls an account stored as a key `metered`, as work there costs money. The reason of a
/// move that nobody pressed keeps that word for the extra charges of a subscription (accounts.md
/// 5.1). Where only the installed version of the client tells no numbers, the skip says so, and no
/// time is known for another look.
pub(super) fn name_causes(store: &Store, skipped: &mut [AccountMoveSkip]) -> Result<()> {
    for skip in skipped {
        let named = match skip.reason {
            MoveSkipReason::Metered => true,
            MoveSkipReason::ReadingUnknown => skip.unanswered.is_none(),
            _ => false,
        };
        if !named {
            continue;
        }
        let Some(row) = store.account(&skip.account_id).map_err(store_failure)? else {
            continue;
        };
        if skip.reason == MoveSkipReason::Metered {
            if row.account.has_no_plan() {
                skip.reason = MoveSkipReason::BillingRouteUnknown;
            }
        } else if let Some(version) = claude_usage::refused_version(&row) {
            skip.client_version = Some(version);
            skip.until = None;
        }
    }
    Ok(())
}

/// Whether some model has only such reasons in its way on the account (accounts.md 5.3), and the
/// first time they lift, absent while one of them has no known time.
fn free_at(
    items: &[serde_json::Value],
    account: &str,
    passing: fn(&str) -> bool,
) -> Option<Option<String>> {
    let waits = |item: &&serde_json::Value| {
        item["account_id"] == account
            && item["reasons"].as_array().is_some_and(|reasons| {
                !reasons.is_empty()
                    && (reasons.iter()).all(|reason| reason.as_str().is_some_and(passing))
            })
    };
    let ends: Vec<_> = items
        .iter()
        .filter(waits)
        .map(|item| item["until"].as_str())
        .collect();
    let ends = (!ends.is_empty()).then_some(ends)?;
    let known = ends.into_iter().collect::<Option<Vec<_>>>();
    Some(known.and_then(|known| known.into_iter().min().map(str::to_owned)))
}

/// The skip of an account that is itself on hold now.
pub(super) fn held_skip(store: &Store, account: &str) -> Result<Option<AccountMoveSkip>> {
    let hold = Hold::on(store, account, now()).map_err(store_failure)?;
    Ok(hold.map(|hold| AccountMoveSkip {
        account_id: hold.account_id,
        reason: MoveSkipReason::AccountHeld,
        until: Some(crate::supervisor::timestamp(hold.until)),
        unanswered: None,
        asked: None,
        client_version: None,
        unread_since: None,
    }))
}

/// Who looked for an account and found none.
pub(super) enum Looked {
    /// ADE itself, as it stopped the agent or tried once more, with the limit prompt if one
    /// caused the stop.
    AtStop(Option<AccountMoveEvidence>),
    /// An open recovery, which looks again by itself.
    InRecovery,
}

/// The accounts that one try treats apart.
#[derive(Clone, Default)]
pub(super) struct Apart {
    /// Left out of the choice.
    pub(super) excluded: BTreeSet<String>,
    /// Their kept reserve has just ended, and the try is for them.
    pub(super) waited: BTreeSet<String>,
    /// The try's download, which is for all of them.
    pub(super) fetch: crate::claude::managed_package::Fetch,
    /// Set when the try left an account out only because its client did not answer.
    pub(super) unanswered: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The try has chosen once more already, for an answer that came after its first choice.
    pub(super) chose_again: bool,
    /// Whoever waits has been told that the questions to a silent client are over.
    pub(super) end_told: bool,
    /// The try is for another version of the client.
    pub(super) updated: bool,
}

/// What a stopped agent waits for behind these skips, if anything: a hold, an overloaded model, the
/// known end of an account's reserve, or another version of the client.
pub(super) fn waits_for(skipped: &[AccountMoveSkip]) -> Option<MoveSignal> {
    let names = |reason: MoveSkipReason| skipped.iter().any(|skip| skip.reason == reason);
    if names(MoveSkipReason::AccountHeld) {
        Some(MoveSignal::AccountHeld)
    } else if names(MoveSkipReason::ModelOverloaded) {
        Some(MoveSignal::ModelOverloaded)
    } else {
        (skipped.iter())
            .any(|skip| {
                skip.keeps_reserve() && skip.until.is_some() || skip.client_version.is_some()
            })
            .then_some(MoveSignal::Slowed)
    }
}

/// A stopped agent whose only way on is behind a hold, an overloaded model or a kept reserve waits
/// for its person, who can lift the hold or name another account (waiting.md 1, `move_blocked`).
/// Without such a skip nothing is written, and a block that still stands stays the same one.
pub(super) fn wait_for_account(
    service: &Service,
    store: &mut Store,
    role: &AdapterRole,
    generation: u64,
    account: &str,
    looked: Looked,
    (skipped, billing): (Vec<AccountMoveSkip>, &MoveBilling),
) -> Result<()> {
    use crate::wire::{events::SubscriptionData, terminals::State};
    let row = super::roles::role_terminal(store, role)?;
    if row.generation != generation || !matches!(row.state, State::Exited | State::Lost) {
        return Ok(());
    }
    if let Some(block) = store.active_move_block(&row.id).map_err(store_failure)? {
        let tried = matches!(looked, Looked::AtStop(_));
        return look_again(service, store, row, block, skipped, billing, tried);
    }
    let evidence = match (waits_for(&skipped), looked) {
        // A recovery that looks for an account says by itself what it waits for.
        (None, _) | (Some(MoveSignal::Slowed), Looked::InRecovery) => return Ok(()),
        (Some(_), Looked::AtStop(Some(evidence))) => evidence,
        (Some(signal), _) => {
            let detail = match signal {
                MoveSignal::AccountHeld => "The account that could take this agent is on hold",
                MoveSignal::ModelOverloaded => {
                    "The model that could take this agent has no capacity at its provider"
                }
                _ if skipped.iter().any(|skip| skip.unanswered.is_some()) => silence::DETAIL,
                _ if skipped.iter().any(|skip| skip.client_version.is_some()) => {
                    "The installed client of the account that could take this agent does not tell \
                     how much of the limit is left"
                }
                _ => "The account that could take this agent keeps the rest of its limit",
            };
            AccountMoveEvidence {
                signal,
                detail: detail.into(),
                reading: None,
                gate_stop: None,
            }
        }
    };
    let at = now();
    let block = AccountMoveBlocked {
        block_id: uuid::Uuid::now_v7().to_string(),
        terminal_id: row.id.clone(),
        role_id: Some(role.id.clone()),
        client: role.client,
        from_account_id: account.into(),
        evidence,
        skipped,
        created_at: crate::supervisor::timestamp(at),
    };
    let letter = MoveLetter {
        billing: billing.clone(),
        ..MoveLetter::default()
    };
    store
        .finish_gate_wait(|store| {
            store.record_move_block_with_letter(&block, &role.id, at, &letter)
        })
        .map_err(store_failure)?;
    crate::tasks::ended::no_account(
        service,
        store,
        &role.id,
        (&row.id, generation),
        crate::tasks::ended::MoveDecision::Waiting(&block, &letter),
        false,
        at,
    )?;
    service.hub.publish(
        SubscriptionData::AccountMoveBlocked { block },
        row.project_id.clone(),
    );
    service.pty.publish_updated(service, store, row)
}

/// Whether the core tries once more at the end of what keeps this account away. Without a known
/// end there is no try.
fn gives_a_try(skip: &AccountMoveSkip) -> bool {
    skip.reason == MoveSkipReason::ModelOverloaded || skip.keeps_reserve()
}

/// Take a later look at the accounts into the standing block, where either names an overloaded
/// model, a kept reserve or an unread account. The block keeps its id, because the person has been
/// told of this wait. `tried`: the look was a try of the core.
fn look_again(
    service: &Service,
    store: &mut Store,
    row: TerminalRecord,
    mut block: AccountMoveBlocked,
    skipped: Vec<AccountMoveSkip>,
    billing: &MoveBilling,
    tried: bool,
) -> Result<()> {
    if !(block.skipped.iter().chain(&skipped)).any(gives_a_try) {
        return Ok(());
    }
    let before = block.skipped.clone();
    let (_, mut letter) = store
        .move_block_for_letter(&block.block_id)
        .map_err(store_failure)?
        .ok_or_else(super::internal)?;
    let before_billing = letter.billing.clone();
    for skip in skipped {
        letter.billing.remove(&skip.account_id);
        if let Some(why) = billing.get(&skip.account_id) {
            letter.billing.insert(skip.account_id.clone(), *why);
        }
        let known = (block.skipped.iter_mut()).find(|known| known.account_id == skip.account_id);
        match known {
            Some(known) => *known = skip,
            None => block.skipped.push(skip),
        }
    }
    if tried {
        let earliest = next_try();
        for skip in &mut block.skipped {
            let until = skip.until.as_deref().and_then(parse_limit_timestamp);
            if skip.keeps_reserve()
                && skip.unanswered.is_none()
                && skip.unread_since.is_none()
                && until.is_some_and(|until| until < earliest)
            {
                skip.until = Some(crate::supervisor::timestamp(earliest));
            }
        }
    }
    if block.skipped == before && letter.billing == before_billing {
        return Ok(());
    }
    store
        .finish_gate_wait(|store| store.update_move_block_with_letter(&block, &letter))
        .map_err(store_failure)?;
    crate::tasks::ended::account_follows(service, store, &row.id);
    service.pty.publish_updated(service, store, row)
}

/// The try after an overload or a kept reserve found no account either: the block that stands says
/// so, and no new one is recorded. `false`: no such try was due. `waited`: the accounts whose kept
/// reserve the try was for.
pub(super) fn still_blocked(
    service: &Service,
    store: &mut Store,
    row: &TerminalRecord,
    waited: &BTreeSet<String>,
    skipped: &[AccountMoveSkip],
    billing: &MoveBilling,
) -> Result<bool> {
    let standing = store.active_move_block(&row.id).map_err(store_failure)?;
    let Some(block) = standing.filter(|block| {
        let ended = |skip: &AccountMoveSkip| {
            skip.reason == MoveSkipReason::ModelOverloaded && skip.until.is_none()
        };
        !waited.is_empty() || block.skipped.iter().any(ended)
    }) else {
        return Ok(false);
    };
    look_again(
        service,
        store,
        row.clone(),
        block,
        skipped.to_vec(),
        billing,
        true,
    )?;
    Ok(true)
}

/// Try a move once more when the overload or the kept reserve that a standing block names is over
/// (pick.md, "An overloaded model"; accounts.md 5.3). The end leaves the block first, so each end
/// gives one try, also after a restart of the core.
pub(crate) fn follow_ends(service: &std::sync::Arc<Service>) {
    let Some(shared) = service.store_handle() else {
        return;
    };
    if service.pty.check_stopping().is_err() {
        return;
    }
    let ended = ended_waits(service, &mut shared.lock().expect("store poisoned"), now());
    let Ok(ended) = ended else {
        service.trace("account.end_follow_failed");
        return;
    };
    for (row, apart) in ended {
        if service.pty.move_once_more(service, &shared, &row, apart) {
            continue;
        }
        let mut store = shared.lock().expect("store poisoned");
        if unread::give_up(service, &mut store, &row).is_err() {
            service.trace("account.end_follow_failed");
        }
        crate::tasks::ended::account_follows(service, &mut store, &row.id);
    }
}

/// The tabs with an end that has come, each with the accounts whose kept reserve ended, and without
/// those whose own look is still to come. `at`: the time of this look.
fn ended_waits(
    service: &std::sync::Arc<Service>,
    store: &mut Store,
    at: i64,
) -> Result<Vec<(TerminalRecord, Apart)>> {
    let core = service.status_data().core.instance_id;
    let mut ended = Vec::new();
    let mut blocks = Vec::<AccountMoveBlocked>::new();
    for reason in [
        MoveSkipReason::ModelOverloaded,
        MoveSkipReason::Slowed,
        MoveSkipReason::ReadingUnknown,
    ] {
        for block in store.move_blocks_naming(reason).map_err(store_failure)? {
            // One block can name several, and two ends at once give one try.
            if !blocks.iter().any(|known| known.block_id == block.block_id) {
                blocks.push(block);
            }
        }
    }
    for mut block in blocks {
        // The try for it can outlive the time that was written before it, as where the computer
        // sleeps meanwhile. Until it is over the agent may still start, and nothing is asked or
        // told; what stands then is looked at by a later pass.
        if service.pty.on_its_way(&block.terminal_id)
            || store
                .terminal(&block.terminal_id)
                .map_err(store_failure)?
                .is_some_and(|row| service.gate_restart_held(&row.id, row.generation))
        {
            continue;
        }
        let mut changed = false;
        let mut waited = BTreeSet::new();
        // While a time is still to come, nobody is told that the questions are over.
        let end_told = !silence::brings_a_try(&block.skipped);
        let (unread, ends) = unread::due(store, &mut block, at)?;
        changed |= !unread.is_empty();
        waited.extend(unread);
        for skip in &mut block.skipped {
            let until = skip.until.as_deref().and_then(parse_limit_timestamp);
            // No overload lasts longer: this end was written by a clock that has been set back.
            let latest = match skip.reason {
                MoveSkipReason::ModelOverloaded => at.saturating_add(pick::CAPACITY_BLOCK_MS),
                _ => i64::MAX,
            };
            if skip.unanswered.is_some() || skip.unread_since.is_some() {
                continue;
            }
            if gives_a_try(skip) && until.is_some_and(|until| until <= at || until > latest) {
                skip.until = None;
                changed = true;
                if skip.keeps_reserve() {
                    waited.insert(skip.account_id.clone());
                }
            }
        }
        let updated = kept_off::updated(service, store, &block, at)?;
        let newer = !updated.is_empty();
        changed |= newer;
        waited.extend(updated);
        match silence::due(store, &core, &mut block, changed, at)? {
            silence::Due::Nothing => {}
            silence::Due::Asks(accounts) => {
                waited.extend(accounts);
                changed = true;
            }
            // The try that another account's end brings goes first. Where it finds nobody, it says
            // that the hour is over (`silence::mark`).
            silence::Due::Stops | silence::Due::Over if changed => {}
            silence::Due::Stops => {
                store
                    .update_move_block_skips(&block)
                    .map_err(store_failure)?;
                crate::tasks::ended::account_follows_at(service, store, &block.terminal_id, at);
                let row = super::terminal(store, &block.terminal_id)?;
                service.pty.publish_updated(service, store, row)?;
                continue;
            }
            silence::Due::Over => {
                silence::end_block(service, store, block)?;
                continue;
            }
        }
        if ends && !changed {
            if silence::left(store, &block)? {
                // A person has stopped the agent within that try, or its recovery is on by now.
                for skip in &mut block.skipped {
                    skip.unread_since = None;
                }
            } else if !silence::brings_a_try(&block.skipped) {
                silence::end_block(service, store, block)?;
                continue;
            }
            store
                .update_move_block_skips(&block)
                .map_err(store_failure)?;
            let row = super::terminal(store, &block.terminal_id)?;
            service.pty.publish_updated(service, store, row)?;
        }
        if changed {
            store
                .update_move_block_skips(&block)
                .map_err(store_failure)?;
            let row = super::terminal(store, &block.terminal_id)?;
            if !service.pty.refresh_stopped_limit(service, store, &row)? {
                service.pty.publish_updated(service, store, row.clone())?;
            }
            let apart = Apart {
                excluded: silence::asked_later(store, &block, &waited)?,
                waited,
                end_told,
                updated: newer,
                ..Apart::default()
            };
            ended.push((row, apart));
        } else if (block.skipped.iter()).any(|skip| gives_a_try(skip) && skip.until.is_some()) {
            // The project can stop moving its agents while this one waits. By a later time than this
            // look's own the wait could seem over, and no try has begun.
            crate::tasks::ended::account_follows_at(service, store, &block.terminal_id, at);
        }
    }
    Ok(ended)
}

/// One look at the waits at this time. Whether it found nothing to try.
#[cfg(test)]
pub(crate) fn looks_at(service: &std::sync::Arc<Service>, store: &mut Store, at: i64) -> bool {
    ended_waits(service, store, at).is_ok_and(|ended| ended.is_empty())
}

/// A plan change can remove a potential successor even from a stopped tab without a retry block.
pub(super) fn follow_plan(service: &Service, shared: &SharedStore, project: &str) {
    let store = shared.lock().expect("store poisoned");
    if publish_waits(service, &store, project).is_err() {
        service.trace("account.plan_follow_failed");
    }
}

fn publish_waits(service: &Service, store: &Store, project: &str) -> Result<()> {
    let tabs = store
        .stopped_terminals(Some(project))
        .map_err(store_failure)?;
    service.pty.refresh_limit_tabs(service, store, &tabs);
    let mut published: BTreeSet<_> = tabs.into_iter().map(|row| row.id).collect();
    for reason in [MoveSkipReason::Slowed, MoveSkipReason::ReadingUnknown] {
        for block in store.move_blocks_naming(reason).map_err(store_failure)? {
            let row = super::terminal(store, &block.terminal_id)?;
            if row.project_id.as_deref() != Some(project) || published.contains(&row.id) {
                continue;
            }
            let timed = (block.skipped.iter()).any(|skip| {
                skip.reason == reason && (skip.until.is_some() || skip.unread_since.is_some())
            });
            if timed {
                published.insert(row.id.clone());
                service.pty.publish_updated(service, store, row)?;
            }
        }
    }
    Ok(())
}

/// When the provider of this pair's model may have capacity again, while it is blocked.
pub(super) fn overloaded_until(store: &Store, pair: &pick::Tuple) -> Result<Option<i64>> {
    let at = now();
    let blocks = CapacityBlock::in_force(store, at).map_err(store_failure)?;
    Ok(CapacityBlock::end(&blocks, pair, pair.effective(), at))
}

/// Keep the standing blocks true to the holds in force: a skipped account keeps the end of its
/// hold while there is one, and loses it when the hold is lifted or has run out. A tab whose
/// block changed is published, so every window sees it without a clock of its own.
pub(crate) fn follow_holds(service: &Service) {
    let Some(store) = service.store_handle() else {
        return;
    };
    if service.pty.check_stopping().is_err() {
        return;
    }
    let mut store = store.lock().expect("store poisoned");
    if follow_holds_in(service, &mut store).is_err() {
        service.trace("account.hold_follow_failed");
    }
}

fn follow_holds_in(service: &Service, store: &mut Store) -> Result<()> {
    let blocks = store
        .move_blocks_naming(MoveSkipReason::AccountHeld)
        .map_err(store_failure)?;
    if blocks.is_empty() {
        return Ok(());
    }
    let holds = Hold::in_force(store, now()).map_err(store_failure)?;
    for mut block in blocks {
        let mut changed = false;
        for skip in &mut block.skipped {
            if skip.reason != MoveSkipReason::AccountHeld {
                continue;
            }
            let until = holds
                .iter()
                .find(|hold| hold.account_id == skip.account_id)
                .map(|hold| crate::supervisor::timestamp(hold.until));
            changed |= skip.until != until;
            skip.until = until;
        }
        if changed {
            store
                .update_move_block_skips(&block)
                .map_err(store_failure)?;
            crate::tasks::ended::account_follows(service, store, &block.terminal_id);
            let row = super::terminal(store, &block.terminal_id)?;
            service.pty.publish_updated(service, store, row)?;
        }
    }
    Ok(())
}

pub(super) fn choose(
    service: &Service,
    db: &SharedStore,
    plan: EffectiveAccountPlan,
    request: pick::Request,
    review: Option<pick::ReviewInput>,
    cwd: &Path,
    (excluded, asked, billing): (BTreeSet<String>, Option<Asked>, &mut MoveBilling),
) -> Result<Pick> {
    let choice = (excluded, asked, None, billing, None);
    choose_after_reset(service, db, plan, request, review, cwd, choice)
}

/// Who asks, the accounts that the start leaves out, what is written down of the choice, and the
/// questions that it may put to a client.
pub(super) type AskedChoice<'a> = (
    Asker,
    BTreeSet<String>,
    Asked,
    gate::Gates,
    &'a mut PressedCharges,
    &'a mut TokenQuestion,
);

/// `choose` for a start that somebody asked for (`Criteria::or_unasked`).
pub(super) fn choose_asked(
    service: &Service,
    db: &SharedStore,
    plan: EffectiveAccountPlan,
    request: pick::Request,
    review: Option<pick::ReviewInput>,
    cwd: &Path,
    (asker, excluded, asked, limit_offers, pressed, token): AskedChoice<'_>,
) -> Result<Pick> {
    let scan = Scan {
        excluded,
        refresh: true,
        passive_catalogue: false,
        own: None,
        proven: None,
        asker,
        limit_offers,
        new_agent: true,
        new_project: false,
    };
    choose_with(
        service,
        db,
        plan,
        request,
        review,
        cwd,
        (
            scan,
            Some(asked),
            Beside {
                pressed: Some(pressed),
                token: Some(token),
                ..Beside::default()
            },
        ),
    )
}

/// The next look at a candidate that is eligible apart from limits or a hold.
pub(super) struct RecoveryLimitWait {
    pub account: String,
    pub until: Option<i64>,
}

/// A reset is a reason to look again. The refused choice supplies the same billing, plan and
/// account gates as a launch, and none of them are waived at the next look.
fn recovery_limit_wait(store: &Store, decision: &Decision) -> Result<Option<RecoveryLimitWait>> {
    let can_lift = |blocker: &pick::Blocker| {
        blocker.lifts != pick::Lifts::Never
            && (passes(blocker.reason)
                || unread_gate(blocker.reason)
                || matches!(
                    blocker.reason,
                    HELD | "vendor_limit_reached"
                        | "share_reached"
                        | "ceiling_reached"
                        | "overflow_maximum_exceeded"
                ))
    };
    let mut waits = Vec::new();
    for candidate in &decision.candidates {
        let Some(id) = &candidate.account_id else {
            continue;
        };
        let blockers = &candidate.blockers;
        if !blockers.iter().all(can_lift)
            || !blockers.iter().any(|blocker| blocker.reason != OVERLOADED)
        {
            continue;
        }
        let Some(row) = store.account(id).map_err(store_failure)? else {
            continue;
        };
        let account = &row.account;
        if account.kind != AccountKind::Subscription
            || account.sign_in.state != SignInState::SignedIn
            || account.payer() != Payer::Plan
        {
            continue;
        }
        let until = blockers
            .iter()
            .map(|blocker| match blocker.lifts {
                pick::Lifts::At(until) => Some(until),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .and_then(|times| times.into_iter().max());
        waits.push(RecoveryLimitWait {
            account: id.clone(),
            until,
        });
    }
    Ok(waits
        .into_iter()
        .min_by_key(|wait| wait.until.unwrap_or(i64::MAX)))
}

type MoveChoice<'a> = (
    BTreeSet<String>,
    Option<Asked>,
    Option<&'a str>,
    &'a mut MoveBilling,
    Option<&'a mut Option<RecoveryLimitWait>>,
);

/// The same, where `proven` is an account whose reset is proven by time: it is judged as it stands
/// after that reset (`duty::as_after_reset`).
pub(super) fn choose_after_reset(
    service: &Service,
    db: &SharedStore,
    plan: EffectiveAccountPlan,
    request: pick::Request,
    review: Option<pick::ReviewInput>,
    cwd: &Path,
    (excluded, asked, proven, billing, recovery_wait): MoveChoice<'_>,
) -> Result<Pick> {
    let scan = Scan::for_core(excluded, proven);
    choose_with(
        service,
        db,
        plan,
        request,
        review,
        cwd,
        (
            scan,
            asked,
            Beside {
                billing: Some(billing),
                recovery_wait,
                ..Beside::default()
            },
        ),
    )
}

/// What a choice may ask a client, and what it writes down beside its answer. Each is for a start of
/// its own kind, so no two of them ever share a question or its time.
#[derive(Default)]
struct Beside<'a> {
    /// The questions about charges of a person's start, within its one budget.
    pressed: Option<&'a mut PressedCharges>,
    /// The one question about a stored token, for a start of an agent that names no account.
    token: Option<&'a mut TokenQuestion>,
    /// Why each account pays otherwise, for the letter about a move of the core.
    billing: Option<&'a mut MoveBilling>,
    /// The next look for a stopped role whose original account can no longer pay.
    recovery_wait: Option<&'a mut Option<RecoveryLimitWait>>,
}

fn choose_with(
    service: &Service,
    db: &SharedStore,
    plan: EffectiveAccountPlan,
    request: pick::Request,
    review: Option<pick::ReviewInput>,
    cwd: &Path,
    (mut scan, asked, beside): (Scan, Option<Asked>, Beside<'_>),
) -> Result<Pick> {
    let Beside {
        mut pressed,
        token,
        billing,
        recovery_wait,
    } = beside;
    let own = scan.own.take();
    let proven = scan.proven.take();
    let asker = scan.asker.clone();
    let mut asked_after_stop = BTreeSet::new();
    let mut unanswered = BTreeSet::new();
    loop {
        let (policy, mut criteria) = prepare(
            service,
            db,
            plan.clone(),
            request.clone(),
            review.clone(),
            cwd,
            scan.clone(),
        )?;
        criteria.named_plan = token.as_deref().and_then(TokenQuestion::named);
        criteria.unanswered.clone_from(&unanswered);
        let mut store = db.lock().expect("store poisoned");
        if let Some(account) = &proven {
            criteria.proven = Proven::of(service, &store, account.clone())?;
        }
        if !still_saved(&store, &criteria.request.project_id, &criteria.plan)? {
            return Err(changed());
        }
        let inputs = criteria.inputs_now(&store)?;
        (criteria.inputs.capacity_blocks).clone_from(&inputs.capacity_blocks);
        let mut decision = criteria.evaluate(&store, &policy, inputs.clone(), None, None)?;
        if let Some(pressed) = pressed.as_deref_mut().filter(|_| asker == Asker::Person)
            && let Some(target) = find_charge_target(
                service,
                &store,
                &criteria.request.project_id,
                &decision,
                Some(pressed),
                |_, row, unread| Ok((unread || stale_for_press(service, &row)).then_some(row)),
            )?
        {
            drop(store);
            pressed.ask(service, target, cwd)?;
            continue;
        }
        // The plan would start on room asked for before a stop at the limit: ask that account once.
        // Without room in the answer the plan goes on to its next account.
        if asker == Asker::Person
            && let pick::Outcome::Selected(selected) = &decision.outcome
            && !unanswered.contains(&selected.account_id)
            && let Some(row) = (store.account(&selected.account_id))
                .map_err(crate::store::dispatch_journal::at!())?
            && let Some(stop) =
                gate::unanswered_stop(service, &store, &row, inputs.at, scan.limit_offers)
                    .map_err(crate::store::dispatch_journal::at!())?
        {
            let askable = gate::can_ask_limits(&row);
            let id = row.account.id;
            drop(store);
            match pressed.as_deref_mut() {
                Some(pressed)
                    if askable
                        && !pressed.wait.is_spent()
                        && asked_after_stop.insert(id.clone()) =>
                {
                    pressed.read_limits_after(service, id, Some(stop.since()));
                }
                _ => {
                    unanswered.insert(id);
                }
            }
            continue;
        }
        let charge_check =
            if (!scan.refresh && asker == Asker::Person) || matches!(asker, Asker::Agent(_)) {
                find_charge_target(
                    service,
                    &store,
                    &criteria.request.project_id,
                    &decision,
                    None,
                    |candidate, row, unread| {
                        charge_check::read_only_check(
                            service,
                            row,
                            candidate,
                            (cwd, inputs.at),
                            matches!(asker, Asker::Agent(_)),
                            unread,
                        )
                    },
                )?
            } else {
                None
            };
        if asker != Asker::Core && matches!(decision.outcome, pick::Outcome::Refused { .. }) {
            let evaluate = |criteria: &Criteria| {
                criteria.evaluate(&store, &policy, inputs.clone(), None, None)
            };
            let refused = (decision, inputs.at);
            decision = criteria.or_unasked(service, &store, &asker, refused, evaluate)?;
            if matches!(decision.outcome, pick::Outcome::Refused { .. }) {
                let refused = (decision, inputs.at);
                decision = criteria.or_own_token(service, &store, &asker, refused, evaluate)?;
            }
        }
        let mut made = Made::now(&store, &criteria, decision, asked.clone())?;
        if let Some(proven) = &criteria.proven {
            proven.unnumbered(&mut made.decision);
        }
        for one in criteria.unasked.iter().filter(|one| one.past_reset) {
            one.unnumbered(&mut made.decision);
        }
        for row in &mut made.decision.candidates {
            row.gates.retain(|item| !gate::is_waived(item));
        }
        let decision = &made.decision;
        return match &decision.outcome {
            pick::Outcome::Selected(selected) => {
                let mut agy = None;
                let mut recovery_account = None;
                if selected.tuple.client == AccountClient::Antigravity {
                    agy = pressed
                        .as_ref()
                        .map(|pressed| pressed.antigravity_reading(&selected.account_id));
                    if scan.refresh && criteria.request.purpose == pick::Purpose::Move {
                        recovery_account = Some(
                            store
                                .account(&selected.account_id)
                                .map_err(crate::store::dispatch_journal::at!())?
                                .ok_or_else(changed)?,
                        );
                    }
                }
                drop(store);
                #[cfg(test)]
                pick::after_choice::run(&criteria.request.project_id, &selected.account_id);
                if let Some(account) = recovery_account {
                    agy = Some(billing_route::read_antigravity_for_recovery(
                        service, &account,
                    ));
                }
                Ok(Pick {
                    charge_read: pressed
                        .as_ref()
                        .is_some_and(|press| press.read(&selected.account_id)),
                    selected: selected.clone(),
                    policy: decision.policy.clone(),
                    criteria,
                    made,
                    agy,
                })
            }
            pick::Outcome::Refused { .. } => {
                let chosen = criteria.request.chosen_client();
                let mut failure = no_room(decision, chosen, own.as_ref());
                if let Some(check) = charge_check {
                    failure.details.insert(CHARGE_CHECK.into(), check);
                }
                if let Some(account) = criteria
                    .models
                    .iter()
                    .find(|model| model.blocker == Some(crate::pty::ANTIGRAVITY_PROOF))
                {
                    failure
                        .details
                        .insert(crate::pty::ANTIGRAVITY_PROOF.into(), json!(account.id));
                }
                criteria.name_by_hand(service, &store, &asker, &mut failure)?;
                if (scan.limit_offers.offers_full_confirmation()
                    || scan.limit_offers.offers_unknown_confirmation())
                    && asker == Asker::Person
                    && failure.code == ErrorCode::NoAccount
                    && let Some(id) = criteria.offer_limit_account(
                        service,
                        &store,
                        decision,
                        &mut failure,
                        (scan.limit_offers, pressed.as_deref()),
                    )?
                    && let Some(pressed) = pressed.as_deref_mut()
                {
                    drop(store);
                    pressed.read_limits(service, id);
                    continue;
                }
                // With a question still open the start is not refused yet, so nothing is written down.
                let open = match token {
                    Some(token) => token.opens(&store, &criteria, &asker, decision)?,
                    None => false,
                };
                if !open {
                    if let Some(billing) = billing {
                        record_move_billing(service, &store, decision, billing);
                    }
                    if let Some(wait) = recovery_wait
                        && matches!(
                            decision.outcome,
                            pick::Outcome::Refused {
                                code: pick::NO_ELIGIBLE_OPTION,
                                ..
                            }
                        )
                    {
                        *wait = recovery_limit_wait(&store, decision)?;
                    }
                    history::refused(service, &mut store, &criteria, &made);
                }
                Err(failure)
            }
        };
    }
}

/// Visit accounts in the picker's order whose blockers a reading might settle.
fn find_charge_target<T>(
    service: &Service,
    store: &Store,
    project: &str,
    decision: &Decision,
    pressed: Option<&PressedCharges>,
    mut accept: impl FnMut(&Candidate, AccountRecord, bool) -> Result<Option<T>>,
) -> Result<Option<T>> {
    if !matches!(decision.outcome, pick::Outcome::Refused { code, .. } if code != PAUSED) {
        return Ok(None);
    }
    for candidate in &decision.candidates {
        let Some(id) = candidate
            .account_id
            .as_deref()
            .filter(|id| pressed.is_none_or(|pressed| pressed.may_ask(id)))
        else {
            continue;
        };
        if !candidate
            .blockers
            .iter()
            .all(|blocker| blocker.reason == "metered" || unread_gate(blocker.reason))
        {
            continue;
        }
        let Some(row) = store.account(id).map_err(store_failure)? else {
            continue;
        };
        let unknown = candidate
            .blockers
            .iter()
            .any(|blocker| unread_gate(blocker.reason));
        if let Some(gate) = charge_read_gates(service, store, &row, project)?
            && let Some(accepted) = accept(candidate, row, gate || unknown)?
        {
            return Ok(Some(accepted));
        }
    }
    Ok(None)
}

/// Save the billing facts under the same store lock that supplied the decision.
fn record_move_billing(
    service: &Service,
    store: &Store,
    decision: &Decision,
    billing: &mut MoveBilling,
) {
    let accounts: BTreeSet<_> = decision
        .candidates
        .iter()
        .filter_map(|candidate| {
            candidate.account_id.as_deref().filter(|_| {
                candidate
                    .blockers
                    .iter()
                    .any(|one| matches!(one.reason, "metered" | "billing_unverified"))
            })
        })
        .collect();
    for id in accounts {
        if let Some(why) = move_skip_billing(service, store, id) {
            billing.insert(id.into(), why);
        }
    }
}

pub(super) fn move_skip_billing(
    service: &Service,
    store: &Store,
    id: &str,
) -> Option<MoveSkipBilling> {
    let row = store.account(id).ok().flatten()?;
    let account = &row.account;
    if account.kind == AccountKind::ApiKey
        || account.payer() == Payer::Key
        || account.client == AccountClient::Codex && service.accounts.proofs.names_a_key(&row)
    {
        Some(MoveSkipBilling::Key(account.client))
    } else if account.kind == AccountKind::Subscription {
        match account.overage {
            AccountOverage::Possible => Some(MoveSkipBilling::PossibleOverage),
            AccountOverage::Unknown => Some(MoveSkipBilling::UncheckedOverage),
            AccountOverage::None => None,
        }
    } else {
        None
    }
}

/// Who asks for a start that names no account. What adehq starts by itself takes only an account
/// with known room.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Asker {
    Core,
    /// An agent, and the account that it runs on itself.
    Agent(Option<String>),
    Person,
}

impl Asker {
    pub(super) fn of(store: &Store, principal: &Principal) -> Result<Self> {
        Ok(match gate::Gates::of(principal) {
            gate::Gates::Pressed
            | gate::Gates::PressedWithoutFull
            | gate::Gates::PressedWithoutUnknown
            | gate::Gates::PressedWithUnknown
            | gate::Gates::PressedByPlan
            | gate::Gates::PressedAtUnknown(_)
            | gate::Gates::PressedAtFull(_) => Self::Person,
            gate::Gates::Asked | gate::Gates::AskedOnOwn => {
                Self::Agent(own_account(store, principal)?)
            }
            gate::Gates::Strict
            | gate::Gates::StrictHandover
            | gate::Gates::StrictRestore
            | gate::Gates::Skipped => Self::Core,
        })
    }

    /// Whether the start may go to this account while no number of it was ever read (accounts.md
    /// 3.4). An agent takes the one that it works on already, so it brings nobody to another.
    fn may_take_unread(&self, account: &str) -> bool {
        match self {
            Self::Core => false,
            Self::Agent(own) => own.as_deref() == Some(account),
            Self::Person => true,
        }
    }
}

/// The account of the generation that asks.
fn own_account(store: &Store, principal: &Principal) -> Result<Option<String>> {
    let (Some(role), Some(generation)) = (&principal.role_id, principal.generation) else {
        return Ok(None);
    };
    let Some(terminal) = store
        .role(role)
        .map_err(store_failure)?
        .and_then(|role| role.terminal_id)
    else {
        return Ok(None);
    };
    let account = store
        .claude_account(&terminal, generation)
        .map_err(store_failure)?;
    Ok(account.map(|account| account.account_id))
}

#[derive(Clone)]
struct Scan {
    excluded: BTreeSet<String>,
    refresh: bool,
    /// Use local catalogue evidence without starting a client version query.
    passive_catalogue: bool,
    own: Option<OwnAccount>,
    proven: Option<String>,
    /// Whether it may fall back to an account that nobody can ask, or that has said nothing yet.
    asker: Asker,
    /// The person's request can name an eligible full account on a second press.
    limit_offers: gate::Gates,
    /// The start of a new agent, which may go to the asking agent's own account on a token
    /// (`Criteria::own_token`).
    new_agent: bool,
    /// The project is not made yet, so it has no folder and no accounts of its own.
    new_project: bool,
}

impl Scan {
    fn for_core(excluded: BTreeSet<String>, proven: Option<&str>) -> Self {
        Self {
            excluded,
            refresh: true,
            passive_catalogue: false,
            own: None,
            proven: proven.map(str::to_owned),
            asker: Asker::Core,
            limit_offers: gate::Gates::Strict,
            new_agent: false,
            new_project: false,
        }
    }
}

/// The session's own account, which has no room. The choice of another one leaves it out, so a
/// refusal takes its reason and its time from here.
#[derive(Clone)]
struct OwnAccount {
    id: String,
    reason: String,
    until: Option<i64>,
    /// Another account was turned down after it was chosen, and nobody knows until when.
    other_unknown: bool,
}

impl OwnAccount {
    /// The first time the session could go on: here, or on an account of the refused choice. An
    /// account that could be free at an unknown time could come sooner, so then there is none.
    /// One that never can take the session does not count.
    fn first(&self, candidates: &[Candidate], retry_at: Option<i64>) -> Option<i64> {
        let unknown = |item: &Candidate| {
            let mut lifts = item.blockers.iter().map(|blocker| blocker.lifts);
            !lifts.clone().any(|lifts| lifts == pick::Lifts::Never)
                && lifts.any(|lifts| lifts == pick::Lifts::Unknown)
        };
        if self.other_unknown || candidates.iter().any(unknown) {
            return None;
        }
        self.until
            .map(|own| retry_at.map_or(own, |other| other.min(own)))
    }
}

fn model_support(
    service: &Service,
    args: &ResolveArgs,
    row: &crate::store::AccountRecord,
    cwd: &Path,
    probe: bool,
) -> Result<(Vec<ModelSupport>, Option<&'static str>, bool)> {
    if let Some(reason) = service.plan_home_blocker(row) {
        return Ok((Vec::new(), Some(reason), false));
    }
    if args.client == AccountClient::ClaudeCode && row.account.kind == AccountKind::Subscription {
        let efforts = levels(args.client);
        let models = service
            .managed_claude_subscription_models(args)?
            .into_iter()
            .map(|id| ModelSupport {
                id: id.into(),
                efforts: efforts.clone(),
            })
            .collect();
        return Ok((models, None, false));
    }
    let (catalogue, pending_version) = service.read_model_catalog_at_cwd(args, cwd, probe)?;
    let unread = (args.client == AccountClient::Codex
        && row.account.sign_in.state == crate::wire::accounts::SignInState::Unknown
        && catalogue.catalog.as_ref().and_then(|status| status.error)
            == Some(crate::wire::accounts::ModelCatalogError::AuthRequired))
    .then_some("vendor_limit_unknown");
    let models = catalogue
        .models
        .into_iter()
        .map(|model| ModelSupport {
            id: model.id,
            efforts: model
                .efforts
                .as_deref()
                .unwrap_or(&catalogue.efforts)
                .iter()
                .filter_map(|name| effort(name))
                .collect(),
        })
        .collect();
    Ok((models, unread, pending_version))
}

/// A session already runs on the agent's own model, or a start names one. Claude Code lists no
/// models per account, so this one counts beside the ones that the table may name. Where a client
/// names a model without its levels, the client's own levels count.
fn keep_own_models(
    request: &pick::Request,
    client: AccountClient,
    account_models: &mut Vec<ModelSupport>,
) {
    if account_models.is_empty() {
        return;
    }
    for (_, id) in request.models().filter(|(of, _)| *of == client) {
        let listed = (account_models.iter()).position(|model| model.id == id);
        let index = match listed {
            Some(index) => index,
            None if client == AccountClient::ClaudeCode => {
                account_models.push(ModelSupport {
                    id: id.into(),
                    efforts: Vec::new(),
                });
                account_models.len() - 1
            }
            None => continue,
        };
        let model = &mut account_models[index];
        if model.efforts.is_empty() {
            model.efforts = levels(client);
        }
    }
}

fn levels(client: AccountClient) -> Vec<Effort> {
    let names = client.definition().capabilities.effort_options;
    names.iter().filter_map(|name| effort(name)).collect()
}

fn prepare(
    service: &Service,
    db: &SharedStore,
    plan: EffectiveAccountPlan,
    request: pick::Request,
    review: Option<pick::ReviewInput>,
    cwd: &Path,
    scan: Scan,
) -> Result<(pick::ActivePolicy, Criteria)> {
    let (policy, accounts, directory) = {
        let store = db.lock().expect("store poisoned");
        let directory = if scan.new_project {
            None
        } else {
            let known = service.managed_catalogue_directory(&store, &request.project_id, cwd)?;
            Some(known.ok_or_else(changed)?)
        };
        let policy = load(service, &store)?;
        let mut accounts = Vec::new();
        for (id, _) in crate::accounts::gate::managed::entries(&plan.plan) {
            if !scan.excluded.contains(id)
                && let Some(account) = store
                    .account(id)
                    .map_err(crate::store::dispatch_journal::at!())?
                && (request.chosen_client()).is_none_or(|chosen| chosen == account.account.client)
            {
                accounts.push(account);
            }
        }
        (policy, accounts, directory)
    };
    let mut profiles = Vec::<Profile>::new();
    let mut models = Vec::new();
    let mut claude_catalogues = BTreeMap::new();
    let mut billing_verified = BTreeSet::new();
    let works_on = match &scan.asker {
        Asker::Agent(own) if scan.new_agent && plan.plan.accounts.is_some() => own.as_ref(),
        _ => None,
    };
    let mut own_token = None;
    let refresh_until = Instant::now() + service.accounts.vendor_timeout;
    let refresh_limits = scan.refresh && scan.asker != Asker::Person;
    for mut row in accounts {
        // A Claude move asks who pays on the selected account. That question also reads charges.
        // Read here only when the charge answer can change which account the plan selects.
        let asks_at_move = request.purpose == pick::Purpose::Move
            && row.account.client == AccountClient::ClaudeCode
            && crate::accounts::moves::metered_refusal(&row).is_none();
        let renewed_charges = refresh_limits
            && !asks_at_move
            && service.extra_charges_need_reading(&row)
            && Instant::now() < refresh_until
            && charge_read_gates(
                service,
                &db.lock().expect("store poisoned"),
                &row,
                &request.project_id,
            )?
            .is_some();
        if renewed_charges {
            let _ = service.read_limits_for_start(&row.account.id);
            let Some(refreshed) = db
                .lock()
                .expect("store poisoned")
                .account(&row.account.id)
                .map_err(crate::store::dispatch_journal::at!())?
            else {
                continue;
            };
            row = refreshed;
        }
        let client = row.account.client;
        let args = ResolveArgs {
            client,
            account_id: Some(row.account.id.clone()),
            role_id: None,
            project_id: (!scan.new_project).then(|| request.project_id.clone()),
        };
        let agy_move = client == AccountClient::Antigravity
            && scan.refresh
            && request.purpose == pick::Purpose::Move;
        let mut agy_blocker = None;
        if agy_move {
            use crate::accounts::moves::RouteFailure;

            let env = billing_environment(service, client)?;
            let budget = refresh_until.saturating_duration_since(Instant::now());
            match service.antigravity_move_route(&row, &env, Some(budget)) {
                Ok(()) => service.refresh_antigravity_for_start(&row, refresh_until),
                Err(RouteFailure::Wait(reason)) => agy_blocker = Some(reason),
                Err(RouteFailure::GiveUp(RecoveryEndReason::Metered)) => {
                    agy_blocker = Some("metered");
                }
                Err(RouteFailure::GiveUp(_)) => {}
            }
        }
        let Ok((mut account_models, unread, pending_version)) = model_support(
            service,
            &args,
            &row,
            cwd,
            !scan.passive_catalogue && !agy_move,
        ) else {
            continue;
        };
        keep_own_models(&request, client, &mut account_models);
        if client == AccountClient::ClaudeCode
            && let Some(list) = service.managed_claude_catalogue(&row)
        {
            for entry in &list {
                let efforts = entry.efforts.as_ref().map_or_else(
                    || levels(client),
                    |names| names.iter().filter_map(|name| effort(name)).collect(),
                );
                for id in std::iter::once(&entry.id).chain(entry.resolved_id.iter()) {
                    if let Some(model) = account_models.iter_mut().find(|model| &model.id == id) {
                        model.efforts.clone_from(&efforts);
                    } else {
                        account_models.push(ModelSupport {
                            id: id.clone(),
                            efforts: efforts.clone(),
                        });
                    }
                }
            }
            claude_catalogues.insert(row.account.id.clone(), list);
        }
        let installed = service
            .resolve_account_gated(&args, gate::Gates::Skipped, false)
            .is_ok();
        for model in &account_models {
            let profile = profiles
                .iter_mut()
                .find(|profile| profile.client == client && profile.model == model.id);
            if let Some(profile) = profile {
                profile.installed |= installed;
                profile.efforts.extend(model.efforts.iter().copied());
                profile.efforts.sort_unstable();
                profile.efforts.dedup();
            } else {
                let moves_session = matches!(
                    client,
                    AccountClient::ClaudeCode | AccountClient::Codex | AccountClient::QwenCode
                );
                profiles.push(Profile {
                    client,
                    model: model.id.clone(),
                    installed,
                    capabilities: (moves_session || client == AccountClient::Antigravity)
                        .then_some(pick::Need::Resume)
                        .into_iter()
                        .collect(),
                    efforts: model.efforts.clone(),
                    moves_session,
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
            // A list goes by what the client has named since. A start asks it again.
            let named_key = !scan.refresh && service.accounts.proofs.names_a_key(&row);
            // Without a supported model Antigravity cannot reach the attempt's fresh proof.
            let no_agy_model = client == AccountClient::Antigravity && account_models.is_empty();
            let verified = if named_key || no_agy_model {
                false
            } else if request.purpose == pick::Purpose::Start
                || (client == AccountClient::Codex
                    && matches!(&request.intent, pick::Intent::Successor(_)))
            {
                if scan.refresh && client == AccountClient::Codex {
                    service.new_plan_route(&row, cwd, &env).is_ok()
                } else {
                    service.prepare_plan_billing(
                        &row,
                        cwd,
                        &mut env.clone(),
                        CodexBilling::New,
                        false,
                    )
                }
            } else if scan.refresh && client == AccountClient::Codex {
                service.recovery_route(&row, cwd, billing).is_ok()
            } else {
                service.move_billing_verified(&row, cwd, billing)
            };
            let token =
                works_on == Some(&row.account.id) && service.pays_by_token(&row, cwd, billing);
            if token {
                own_token = Some(row.account.id.clone());
            } else if verified {
                billing_verified.insert(row.account.id.clone());
            }
            if (token || verified)
                && refresh_limits
                && !renewed_charges
                && client.definition().capabilities.limit_probe.is_some()
                && Instant::now() < refresh_until
                && {
                    let store = db.lock().expect("store poisoned");
                    gate::refuse_held(&store, &row.account.id).is_ok()
                }
                && (match request.purpose {
                    pick::Purpose::Start => service.start_verdict(&row),
                    pick::Purpose::Move => service.recovery_verdict(&row),
                } == LimitVerdict::Unknown
                    || gate_unknown(service, db, &row, &request.project_id)?)
            {
                let _ = service.read_limits_for_start(&row.account.id);
            }
        }
        models.push(AccountModels {
            named_codex_key: client == AccountClient::Codex
                && service.accounts.proofs.names_a_key(&row),
            id: row.account.id,
            models: account_models,
            blocker: agy_blocker.or(unread),
            pending_version,
        });
    }
    if directory.is_some()
        && service.managed_catalogue_directory(
            &db.lock().expect("store poisoned"),
            &request.project_id,
            cwd,
        )? != directory
    {
        return Err(changed());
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
            // Read with every evaluation (`inputs_now`). The choice keeps the blocks it saw.
            holds: Vec::new(),
            capacity_blocks: Vec::new(),
            review,
        },
        request,
        models,
        claude_catalogues,
        excluded: scan.excluded,
        proven: None,
        unasked: Vec::new(),
        own_token,
        named_plan: None,
        token_admitted: false,
        unanswered: BTreeSet::new(),
    };
    Ok((policy, criteria))
}

/// Whether a start there meets a gate that the stored reading does not settle: one that shows room
/// can lack the window that a share needs.
fn gate_unknown(
    service: &Service,
    db: &SharedStore,
    row: &AccountRecord,
    project: &str,
) -> Result<bool> {
    let blockers = crate::accounts::gate::start_blockers(
        &db.lock().expect("store poisoned"),
        row,
        Some(project),
        now(),
        service.accounts.limits.fresh_ms,
    )
    .map_err(store_failure)?;
    Ok(blockers
        .iter()
        .any(|(reason, _)| reason.ends_with("_unknown")))
}

/// Before a new session that the plan picked an account for and nobody pressed for: its client says
/// now who is signed in (accounts.md 5.3). The choice itself has just asked Codex. Called with no
/// store lock held.
pub(super) fn check_unpressed(
    service: &Service,
    db: &SharedStore,
    pick: &Pick,
    cwd: &Path,
) -> Result<()> {
    let (client, id) = (pick.selected.tuple.client, &pick.selected.account_id);
    if client != AccountClient::ClaudeCode {
        return Ok(());
    }
    let row = {
        let store = db.lock().expect("store poisoned");
        store.account(id).map_err(store_failure)?
    };
    let env = billing_environment(service, client)?;
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: false,
    };
    let row = row.ok_or_else(changed)?;
    if pick.on_own_token() {
        service.check_own_payer(&row, cwd, billing)
    } else {
        service.check_payer(&row, cwd, billing)
    }
}

/// How long a start that an agent asked for has walked over the accounts of the plan. Each silent
/// client keeps it waiting for the bound of one question, and the agent's command waits 85 s
/// (docs/contracts/control.md 2.5).
pub(super) struct Walk {
    until: Option<std::time::Instant>,
    asked: bool,
}

impl Walk {
    pub(super) fn begins(service: &Service, by_agent: bool) -> Self {
        // 25 s with the 15 s of a question: the last account begun before it still answers in time.
        let bound = service.accounts.vendor_timeout * 5 / 3;
        Self {
            until: by_agent.then(|| std::time::Instant::now() + bound),
            asked: false,
        }
    }

    /// Whether its time is used up.
    pub(super) fn spent(&self) -> bool {
        (self.until).is_some_and(|until| std::time::Instant::now() >= until)
    }

    /// Whether no further account is asked. The first one always is.
    pub(super) fn over(&mut self) -> bool {
        let further = std::mem::replace(&mut self.asked, true);
        further && self.spent()
    }
}

/// The refusal of a start that nobody pressed while the client says nothing of who is signed in.
pub(super) fn payer_unanswered(account: &str) -> super::Failure {
    error(
        ErrorCode::Conflict,
        "The client on the account did not say who is signed in. Try again in a minute",
        true,
        json!({"reason": "sign_in_unanswered", "account_id": account}),
    )
}

/// Whether a start waits only for the word of the client on the account.
pub(super) fn is_payer_unanswered(cause: &super::Failure) -> bool {
    cause.code == ErrorCode::Conflict
        && (cause.details.get("reason")).is_some_and(|reason| reason == "sign_in_unanswered")
}

pub(super) fn billing_unverified(account: &str) -> super::Failure {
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

/// The owner, at the computer or on their paired phone.
pub(crate) fn is_person(principal: &Principal) -> bool {
    matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone)
}

pub(super) fn paused(service: &Service, store: &Store, project: &str) -> Result<bool> {
    let policy = load(service, store)?;
    Ok(policy.projects.get(project).is_some_and(|rule| rule.paused))
}

/// The one check of a project's pause for a launch that the person did not ask for, on whatever
/// account (pick.md, calling from role and worker starts). The picker refuses its own choice
/// there to everyone.
pub(super) fn refuse_paused(service: &Service, store: &Store, project: &str) -> Result<()> {
    if paused(service, store, project)? {
        return Err(error(
            ErrorCode::Conflict,
            PAUSED_WORDS,
            false,
            json!({"reason": PAUSED}),
        ));
    }
    Ok(())
}

/// `refuse_paused` for a request: the person may start in a paused project.
pub(super) fn check_pause(
    service: &Service,
    store: &Store,
    asks: &Principal,
    project: &str,
) -> Result<()> {
    if is_person(asks) {
        return Ok(());
    }
    refuse_paused(service, store, project)
}

/// Agents and the CLI read these words as they are.
const PAUSED_WORDS: &str = "The project is paused. The pause can be lifted on the owner's \
     computer: Settings → Model selection.";

pub(super) fn changed() -> super::Failure {
    error(
        ErrorCode::Conflict,
        "The account pick changed before launch",
        true,
        json!({"reason": "pick_state_changed"}),
    )
}

/// The chosen account was put on hold between the choice and the start. The start picks again
/// (`held_since_choice`); one that was already admitted settles with this.
fn held_after_choice(hold: &Hold) -> super::Failure {
    error(
        ErrorCode::Conflict,
        "The chosen account was put on hold before launch",
        true,
        json!({
            "reason": "pick_state_changed",
            "account_id": hold.account_id,
            "until": crate::supervisor::timestamp(hold.until),
        }),
    )
}

/// The same for a chosen model whose provider refused another agent meanwhile.
fn overloaded_after_choice(until: Option<i64>) -> super::Failure {
    let mut failure = changed();
    let until = json!(until.map(crate::supervisor::timestamp));
    failure.details.insert("until".into(), until);
    failure
}

/// Whether to choose again: the account was put on hold, or its model overloaded.
pub(super) fn held_since_choice(cause: &super::Failure) -> bool {
    cause.details.get("reason") == Some(&json!("pick_state_changed"))
        && cause.details.contains_key("until")
}

fn candidate_details(item: &Candidate, own: Option<&OwnAccount>) -> serde_json::Value {
    let reasons: Vec<_> = item
        .blockers
        .iter()
        .filter(|blocker| {
            // In a same-session refusal, a reserve already explains this window's closure.
            own.is_none()
                || blocker.reason != PROJECT_THRESHOLD
                || !item.blockers.iter().any(|room| {
                    room.reason == route::NO_ROOM
                        && room.lifts == blocker.lifts
                        && room.lifts != pick::Lifts::Never
                })
        })
        .map(|blocker| blocker.reason)
        .collect();
    let mut row = json!({
        "account_id": item.account_id,
        "client": item.tuple.client,
        "model": item.tuple.model,
        "effort": item.effort,
        "reasons": reasons,
    });
    if let Some(until) = held_until(&item.blockers).or_else(|| passing_end(&item.blockers)) {
        row["until"] = json!(until);
    }
    if let Some(own) = own.filter(|own| item.account_id.as_ref() == Some(&own.id)) {
        row["reasons"] = json!([own.reason]);
        row["until"] = json!(own.until.map(crate::supervisor::timestamp));
    }
    row
}

/// `chosen`: the client that somebody chose, which the refusal names.
fn no_room(
    decision: &Decision,
    chosen: Option<AccountClient>,
    own: Option<&OwnAccount>,
) -> super::Failure {
    let pick::Outcome::Refused { code, retry_at } = decision.outcome else {
        return changed();
    };
    let retry_at = own.map_or(retry_at, |own| own.first(&decision.candidates, retry_at));
    let mut reasons: Vec<_> = decision
        .candidates
        .iter()
        .map(|item| candidate_details(item, own))
        .collect();
    // Refused before any model was weighed, so there is none to name.
    if let Some(client) = chosen
        && [pick::NO_ACCOUNT_IN_PLAN, pick::CLIENT_NOT_IN_TABLE].contains(&code)
    {
        reasons.push(json!({
            "account_id": null, "client": client, "model": null, "effort": null, "reasons": [code],
        }));
    }
    let held = reasons.iter().any(|row| row["reasons"] == json!([HELD]));
    let on = chosen.map(crate::notifications::client_name);
    let message: String = match (code, on) {
        (PAUSED, _) => PAUSED_WORDS.into(),
        (pick::CLIENT_NOT_IN_TABLE, Some(name)) => {
            format!("The project's plan has no model for {name}. Choose a model or an account.")
        }
        (pick::NO_ACCOUNT_IN_PLAN, Some(name)) => {
            format!("The project account plan has no account of {name}")
        }
        _ => {
            let on = on.map(|name| format!(" on {name}")).unwrap_or_default();
            let held = if held {
                " while an account is on hold"
            } else {
                ""
            };
            format!("The project account plan has no eligible launch{on}{held}")
        }
    };
    let mut failure = error(
        ErrorCode::NoAccount,
        &message,
        true,
        json!({"reason": code, "retry_at": retry_at.map(crate::supervisor::timestamp), "candidates": reasons}),
    );
    if let Some(client) = chosen {
        failure.details.insert("client".into(), json!(client));
    }
    if let Some(slowed) = &decision.slowed_from {
        (failure.details).insert(SLOWED_FROM.into(), slowed_from(slowed));
    }
    failure
}

/// The same where the account that nobody has checked is the one without room.
fn no_open_account(client: AccountClient, cause: &super::Failure) -> super::Failure {
    let (reason, until) = (route::reason_of(cause), route::until_of(&cause.details));
    error(
        ErrorCode::NoAccount,
        &cause.message,
        true,
        json!({"reason": reason, "retry_at": until, "client": client, "candidates": [{
            "account_id": cause.details.get("account_id"), "client": client, "model": null,
            "effort": null, "reasons": [reason], "until": until,
        }]}),
    )
}

/// Where a refusal and a preview say that slowing down near a limit changed the choice.
const SLOWED_FROM: &str = "slowed_from";

fn slowed_from(slowed: &pick::SlowedFrom) -> serde_json::Value {
    json!({
        "account_id": slowed.account_id,
        "reason": slowed.reason,
        "window": slowed.window,
        "used_percent": slowed.used_percent,
        "until": slowed.until.map(crate::supervisor::timestamp),
    })
}

/// The account of an agent that starts with its project, by the list which that project will get:
/// what the plan of the creation shows and the start then names (projects.md 2.1). Read-only, so a
/// limit that nobody has read refuses nothing here: the launch reads it.
pub(crate) fn first_account(
    service: &Service,
    db: &SharedStore,
    plan: AccountPlan,
    role: &crate::wire::projects::CreateRole,
    cwd: &Path,
) -> Result<String> {
    let set = ControlSet::for_owner_key(&role.key);
    let standing = role.standing.is_some() || matches!(set, ControlSet::Pm | ControlSet::Lead);
    let kind = if standing {
        Kind::Standing
    } else {
        Kind::Implementation
    };
    // No project has this id, so nothing is spent and no table of its own is set.
    let project = uuid::Uuid::nil().to_string();
    let of_client = {
        let store = db.lock().expect("store poisoned");
        let clients = (Some(role.client), None);
        let open = unchecked_account(
            service,
            &store,
            (&project, &plan),
            kind,
            clients,
            None,
            &Asker::Person,
        )?;
        if let Some((client, account)) = open {
            let row = store.account(&account).map_err(store_failure)?;
            let entry = gate::managed::entry(&plan, &account);
            let full = match row.as_ref().zip(entry) {
                Some((row, entry)) => {
                    let at = now();
                    let fresh_ms = service.accounts.limits.fresh_ms;
                    gate::reached(&store, row, (&project, entry), at, fresh_ms)
                        .map_err(store_failure)?
                }
                None => None,
            };
            return full.map_or(Ok(account), |cause| Err(no_open_account(client, &cause)));
        }
        let mut first = None;
        for (id, _) in gate::managed::entries(&plan) {
            let row = store.account(id).map_err(store_failure)?;
            let row = row.filter(|row| {
                row.removed_at.is_none()
                    && row.account.client == role.client
                    && crate::accounts::moves::metered_refusal(row).is_none()
            });
            if row.is_some() {
                first = Some(id.to_owned());
                break;
            }
        }
        first
    };
    let asks = Asks {
        client: role.client,
        client_chosen: true,
        model: role.model.as_deref(),
        effort: role.effort.as_deref().and_then(Effort::level),
    };
    let request = named_start(&project, kind, true, asks);
    let plan = EffectiveAccountPlan {
        source: AccountPlanSource::Project,
        revision: 0,
        plan,
    };
    let scan = Scan {
        excluded: BTreeSet::new(),
        refresh: false,
        passive_catalogue: false,
        own: None,
        proven: None,
        asker: Asker::Person,
        limit_offers: gate::Gates::Strict,
        new_agent: false,
        new_project: true,
    };
    let (policy, mut criteria) = prepare(service, db, plan, request, None, cwd, scan)?;
    let decision = {
        let store = db.lock().expect("store poisoned");
        let inputs = criteria.inputs_now(&store)?;
        let drafted = |criteria: &Criteria| criteria.drafted(&store, &policy, inputs.clone());
        let decision = drafted(&criteria)?;
        if matches!(decision.outcome, pick::Outcome::Refused { .. }) {
            let refused = (decision, inputs.at);
            criteria.or_unasked(service, &store, &Asker::Person, refused, drafted)?
        } else {
            decision
        }
    };
    let (code, retry_at) = match &decision.outcome {
        pick::Outcome::Selected(row) => return Ok(row.account_id.clone()),
        pick::Outcome::Refused { code, retry_at } => (*code, *retry_at),
    };
    let unread = decision.candidates.iter().find_map(|row| {
        let mut reasons = row.blockers.iter().map(|blocker| blocker.reason);
        (!row.blockers.is_empty() && reasons.all(|reason| reason.ends_with("_unknown")))
            .then(|| row.account_id.clone())
            .flatten()
    });
    if let Some(account) = unread {
        return Ok(account);
    }
    // The start names the account, so it needs no model of the table. And an account that refuses a
    // start itself says better what to do: sign in, or install the program.
    if let Some(id) = of_client
        && (code == pick::CLIENT_NOT_IN_TABLE
            || retry_at.is_none()
                && service
                    .resolve_account_gated(
                        &ResolveArgs {
                            client: role.client,
                            account_id: Some(id.clone()),
                            role_id: None,
                            project_id: None,
                        },
                        gate::Gates::Skipped,
                        false,
                    )
                    .is_err())
    {
        return Ok(id);
    }
    let mut failure = no_room(&decision, Some(role.client), None);
    let store = db.lock().expect("store poisoned");
    criteria.name_by_hand(service, &store, &Asker::Person, &mut failure)?;
    Err(failure)
}

/// Read-only routing for a saved plan or an editor draft. No vendor probes or
/// reservation writes are performed while the owner edits a row.
pub(crate) fn preview(
    service: &Service,
    db: &SharedStore,
    args: &crate::wire::accounts::AccountPlanPreviewArgs,
) -> Result<crate::wire::JsonObject> {
    use crate::wire::{
        accounts::AccountPlanPreviewArgs, agents::AdapterVerification, terminals::State,
    };

    let automatic = matches!(args, AccountPlanPreviewArgs::AutomaticAccounts { .. });
    let (project_id, role_id, draft, chosen) = match args {
        AccountPlanPreviewArgs::Launch(args) => return route::preview_launch(service, db, args),
        AccountPlanPreviewArgs::Role {
            project_id,
            role_id,
            plan,
        } => (project_id, Some(role_id.as_str()), plan.as_ref(), None),
        AccountPlanPreviewArgs::Start {
            project_id, client, ..
        } => (project_id, None, None, *client),
        AccountPlanPreviewArgs::AutomaticAccounts {
            project_id, plan, ..
        } => (project_id, None, plan.as_ref(), None),
    };

    let (role, plan, active, adapter, chosen_by, came_from, outcome, cwd) = {
        let store = db.lock().expect("store poisoned");
        let role = role_id
            .map(|id| super::roles::live_role(&store, id))
            .transpose()?;
        if let Some(role) = &role
            && role.project_id != *project_id
        {
            return Err(super::not_found("role", &role.id));
        }
        super::roles::role_project_record(&store, project_id)?;
        let saved = store
            .project_account_plan(project_id)
            .map_err(store_failure)?;
        let draft = draft.cloned().unwrap_or_else(|| saved.adoption_draft());
        let plan = EffectiveAccountPlan {
            source: AccountPlanSource::Project,
            revision: saved.revision,
            plan: store.with_accounts(draft).map_err(store_failure)?,
        };
        let terminal = stored_role_terminal(&store, role.as_ref())?;
        let (active, adapter) = if let Some(row) = &terminal
            && row.state == State::Running
            && let Some(adapter) = store
                .claude_generation(&row.id, row.generation)
                .map_err(store_failure)?
            && adapter.binding.session.verification == AdapterVerification::Verified
            && role
                .as_ref()
                .is_some_and(|role| adapter.binding.role_id == role.id)
            && service
                .pty
                .get(&row.id)
                .and_then(|session| session.running())
                .is_some_and(|running| running.generation == row.generation)
        {
            (
                store
                    .claude_account(&row.id, row.generation)
                    .map_err(store_failure)?,
                Some(adapter),
            )
        } else {
            (None, None)
        };
        let cwd = stored_launch_cwd(
            service,
            &store,
            project_id,
            role.as_ref(),
            terminal.as_ref(),
        )?;
        // The account and the last switch are told of one launch, the tab's current one.
        let (mut chosen_by, mut came_from, mut outcome) = (None, None, None);
        if let Some((role, row)) = role.as_ref().zip(terminal.as_ref())
            && let Some(stay) = store
                .account_stay(&row.id, row.generation)
                .map_err(store_failure)?
        {
            if let Some(account) = &active {
                chosen_by = account_chosen_by(&store, &role.id, account, &stay)?;
                if chosen_by == Some(BY_PLAN)
                    && let Some(id) = &stay.decision
                {
                    let decision = store.pick_decision(id).map_err(store_failure)?;
                    came_from = decision.filter(|decision| decision.slowed_from.is_some());
                }
            }
            outcome = switch_outcome(&store, role, &row.id, &stay)?;
        }
        (
            role, plan, active, adapter, chosen_by, came_from, outcome, cwd,
        )
    };
    let active_id = active.as_ref().map(|row| row.account_id.as_str());
    let mut unchecked = None;
    let (request, review) = if let Some(role) = &role {
        let (kind, review) = active_route(db, role)?;
        let store = db.lock().expect("store poisoned");
        let request = match active_id {
            Some(id) => successor(&store, role, kind, id)?,
            // Nothing runs, so this is what the next start would take.
            None => {
                let held = chosen_client(&store, role)?;
                let plan = (project_id.as_str(), &plan.plan);
                let clients = (held, Some(role.client));
                unchecked =
                    unchecked_account(service, &store, plan, kind, clients, None, &Asker::Person)?;
                let asks = Asks::within(held);
                named_start(project_id, kind, false, asks)
            }
        };
        (request, review)
    } else {
        if !automatic {
            let store = db.lock().expect("store poisoned");
            let plan = (project_id.as_str(), &plan.plan);
            let kind = Kind::Implementation;
            unchecked = unchecked_account(
                service,
                &store,
                plan,
                kind,
                (chosen, None),
                None,
                &Asker::Person,
            )?;
        }
        let asks = Asks::within(chosen);
        let request = named_start(project_id, Kind::Implementation, true, asks);
        (request, None)
    };
    let scan = Scan {
        excluded: active_id.into_iter().map(str::to_owned).collect(),
        refresh: false,
        passive_catalogue: automatic,
        own: None,
        proven: None,
        asker: Asker::Core,
        limit_offers: gate::Gates::Strict,
        new_agent: false,
        new_project: false,
    };
    // The start would meet the account's own checks, so what is offered has passed them.
    let refused = if let Some((client, account)) = &unchecked {
        let to = (*client, account.as_str());
        match route::startable_by_draft(service, db, (project_id, &plan.plan), to) {
            Err(cause) if !route::stands_in_the_way(&cause) => return Err(cause),
            passed => passed.err(),
        }
    } else {
        None
    };
    let (policy, mut criteria) = prepare(service, db, plan, request, review, cwd.as_path(), scan)?;
    let move_preview = active_id.is_some() && criteria.plan.plan.auto_move;
    let needs_person = if move_preview {
        needing_person(service, db, &criteria.plan)?
            .into_iter()
            .collect()
    } else {
        BTreeSet::new()
    };
    let store = db.lock().expect("store poisoned");
    let limits = service.editor_plan_limits(&store, project_id, &criteria.plan.plan)?;
    let inputs = criteria.inputs_now(&store)?;
    let drafted = |criteria: &Criteria| criteria.drafted(&store, &policy, inputs.clone());
    let mut decision = drafted(&criteria)?;
    let automatic_accounts = automatic
        .then(|| automatic_rows(service, &store, &criteria, &decision, cwd.as_path()))
        .transpose()?;
    let start_preview = active.is_none() && unchecked.is_none() && role.is_none();
    let source = active_id
        .filter(|_| move_preview)
        .map(|id| store.account(id).map_err(store_failure))
        .transpose()?
        .flatten();
    let can_move = |candidate: &Candidate, row: &AccountRecord| {
        charge_check::can_move(
            service,
            candidate,
            row,
            source.as_ref().zip(adapter.as_ref()),
            &needs_person,
        )
    };
    let charge_check = if !automatic && (move_preview || start_preview) {
        find_charge_target(
            service,
            &store,
            project_id,
            &decision,
            None,
            |candidate, row, unread| {
                if move_preview && !unread && !can_move(candidate, &row) {
                    return Ok(None);
                }
                charge_check::read_only_check(
                    service,
                    row,
                    candidate,
                    (cwd.as_path(), inputs.at),
                    move_preview,
                    unread,
                )
            },
        )?
    } else {
        None
    };
    // What the next press would take. A running agent's next account is a move, which looks
    // strictly.
    if !automatic && active.is_none() && matches!(decision.outcome, pick::Outcome::Refused { .. }) {
        let refused = (decision, inputs.at);
        decision = criteria.or_unasked(service, &store, &Asker::Person, refused, drafted)?;
    }
    let (next, reason, retry_at) = match &decision.outcome {
        pick::Outcome::Selected(row) => {
            let transition = match (active.is_some(), row.session) {
                (false, _) => "start",
                (true, pick::SessionUse::Move | pick::SessionUse::Resume) => "resume",
                (true, pick::SessionUse::New) => "handover",
            };
            (
                Some(json!({
                    "account_id": row.account_id, "client": row.tuple.client,
                    "model": row.tuple.model, "transition": transition
                })),
                None,
                None,
            )
        }
        pick::Outcome::Refused { code, retry_at } => {
            let reason = decision
                .candidates
                .iter()
                .filter(|row| row.account_id.as_deref() != active_id && row.account_id.is_some())
                .find_map(|row| row.blockers.first().map(|blocker| blocker.reason))
                .unwrap_or(code);
            (
                None,
                Some(reason),
                retry_at.map(crate::supervisor::timestamp),
            )
        }
    };
    let (next, reason, retry_at) = match (unchecked, refused) {
        (Some(_), Some(cause)) => (
            None,
            Some(route::reason_of(&cause)),
            route::until_of(&cause.details),
        ),
        (Some((client, account)), None) => {
            let same = role.as_ref().filter(|role| role.client == client);
            let model = same.and_then(|role| role.model.clone()).unwrap_or_default();
            let start = json!({
                "account_id": account, "client": client, "model": model, "transition": "start"
            });
            (Some(start), None, None)
        }
        (None, _) => (next, reason.map(str::to_owned), retry_at),
    };
    let mut seen = BTreeSet::new();
    let taken = next.as_ref().and_then(|next| next["account_id"].as_str());
    let mut skipped = Vec::new();
    for row in &decision.candidates {
        let (Some(id), Some(blocker)) = (row.account_id.as_deref(), row.blockers.first()) else {
            continue;
        };
        if Some(id) == active_id
            || taken == Some(id)
            || !seen.insert(id)
            || matches!(&decision.outcome, pick::Outcome::Selected(selected) if selected.account_id == id)
        {
            continue;
        }
        let mut skip = json!({"account_id": id, "reason": blocker.reason});
        if active_id.is_some()
            && next.is_none()
            && criteria.plan.plan.auto_move
            && matches!(decision.outcome, pick::Outcome::Refused { code, .. } if code != PAUSED)
            && blocker.reason == "metered"
            && let Some(target) = store.account(id).map_err(store_failure)?
            && can_move(row, &target)
            && let Some(remaining) = charge_check::known_charge_remaining(
                service,
                cwd.as_path(),
                row,
                target,
                inputs.at,
            )?
        {
            skip["remaining_percent"] = json!(remaining);
        }
        skipped.push(skip);
    }

    let current_slowdown = if let Some(record) = &came_from {
        let snapshot =
            Snapshot::for_draft(&store, inputs, &criteria.plan).map_err(store_failure)?;
        // The successor scan excludes the running account for its own question.
        pick::current_slowdown(
            &policy,
            &snapshot,
            record,
            &criteria.claude_catalogues,
            &|id, tuple, effort| {
                if Some(id) == active_id {
                    None
                } else {
                    criteria.account_model_blocker(id, tuple, effort)
                }
            },
        )
    } else {
        None
    };
    let active = active.map(|row| {
        let mut active = json!({"account_id": row.account_id, "client": row.client});
        if let Some(by) = chosen_by {
            active["chosen_by"] = json!(by);
        }
        if let Some(slowed) = &current_slowdown {
            active[SLOWED_FROM] = slowed_from(slowed);
        }
        active
    });
    let slowed = decision.slowed_from.as_ref().filter(|_| next.is_none());
    let slowed = slowed.map(slowed_from);
    let mut answer = crate::ipc::object(json!({
        "outcome": outcome,
        "active": active,
        "next": next, "reason": reason, "retry_at": retry_at, "limits": limits,
        "auto_move": criteria.plan.plan.auto_move, "skipped": skipped
    }));
    if let Some(rows) = automatic_accounts {
        answer.insert("automatic_accounts".into(), json!(rows));
    }
    if next.is_none()
        && let Some(check) = charge_check
    {
        answer.insert(CHARGE_CHECK.into(), check);
    }
    answer.extend(slowed.map(|slowed| (SLOWED_FROM.into(), slowed)));
    Ok(answer)
}

fn automatic_rows(
    service: &Service,
    store: &Store,
    criteria: &Criteria,
    decision: &Decision,
    cwd: &Path,
) -> Result<Vec<serde_json::Value>> {
    let mut rows = Vec::new();
    let paused = matches!(
        decision.outcome,
        pick::Outcome::Refused {
            code: "project_paused",
            ..
        }
    );
    for (id, _) in gate::managed::entries(&criteria.plan.plan) {
        let Some(row) = store.account(id).map_err(store_failure)? else {
            continue;
        };
        let account = &row.account;
        if account.has_no_plan() {
            continue;
        }
        let pending_version = criteria
            .models
            .iter()
            .any(|models| models.id == id && models.pending_version);
        let mut candidates = decision
            .candidates
            .iter()
            .filter(|candidate| candidate.account_id.as_deref() == Some(id));
        let blocks_admission = |blocker: &pick::Blocker| blocker.reason != "primary_available";
        let needs_catalogue = |blocker: &pick::Blocker| {
            matches!(
                blocker.reason,
                "account_model_unavailable" | "model_unsupported"
            )
        };
        let admitted = candidates
            .clone()
            .any(|candidate| !candidate.blockers.iter().any(blocks_admission));
        let catalogue_pending = pending_version
            && candidates.clone().any(|candidate| {
                candidate.blockers.iter().any(needs_catalogue)
                    && candidate
                        .blockers
                        .iter()
                        .filter(|blocker| blocks_admission(blocker))
                        .all(needs_catalogue)
            });
        let reason = if paused {
            Some("project_paused")
        } else if admitted || catalogue_pending {
            None
        } else {
            let mut blockers = candidates
                .clone()
                .flat_map(|candidate| &candidate.blockers)
                .filter(|blocker| blocks_admission(blocker))
                .filter(|blocker| !pending_version || !needs_catalogue(blocker));
            let reason = blockers
                .clone()
                .find(|blocker| matches!(blocker.reason, "metered" | "billing_unverified"))
                .or_else(|| blockers.next())
                .map_or("no_eligible_option", |blocker| blocker.reason);
            // This counts a dated answer for the summary only. The picker still needs a fresh read.
            let may_count_after_recheck = reason == "metered"
                && account.overage == AccountOverage::Unknown
                && row
                    .charges
                    .last_known_extra_charges()
                    .is_some_and(|last| last.overage == AccountOverage::None && !last.check_failed)
                && candidates.any(|candidate| {
                    candidate
                        .blockers
                        .iter()
                        .filter(|blocker| blocks_admission(blocker))
                        .all(|blocker| blocker.reason == "metered" || unread_gate(blocker.reason))
                })
                && charge_read_gates(service, store, &row, &criteria.request.project_id)?.is_some();
            if reason == "metered"
                && account.overage == AccountOverage::Unknown
                && service.signed_in_by_token(&row)
            {
                Some("billing_unverified")
            } else if !may_count_after_recheck {
                Some(reason)
            } else if !charge_route_verified(service, row.clone(), cwd)? {
                Some("billing_unverified")
            } else if account.client == AccountClient::ClaudeCode && claude_usage::not_asked(&row) {
                Some(
                    blockers
                        .find(|blocker| unread_gate(blocker.reason))
                        .map_or(reason, |blocker| blocker.reason),
                )
            } else {
                None
            }
        };
        let reason = if account.client == AccountClient::Antigravity
            && reason == Some("billing_unverified")
        {
            Some(
                billing_route::antigravity_settings(service, &row)
                    .err()
                    .unwrap_or(billing_route::AntigravityRefusal::SubscriptionUnverified)
                    .reason(),
            )
        } else {
            reason
        };
        let charge_note = automatic_charge_note(account, reason);
        let mut answer = json!({"account_id": id, "reason": reason, "charge_note": charge_note});
        if catalogue_pending {
            answer["catalogue_pending"] = json!(true);
        }
        rows.push(answer);
    }
    Ok(rows)
}

fn automatic_charge_note(
    account: &crate::wire::accounts::Account,
    reason: Option<&str>,
) -> Option<&'static str> {
    match reason {
        Some("metered" | "project_paused") if account.overage == AccountOverage::Possible => {
            Some("possible")
        }
        Some("metered" | "billing_unverified" | "project_paused")
            if account.payer() == Payer::Token =>
        {
            Some("token")
        }
        Some("metered" | "billing_unverified" | "project_paused")
            if account.client != AccountClient::Antigravity
                && !account.client.definition().capabilities.payer_shown =>
        {
            Some("payer_unseen")
        }
        Some("metered" | "project_paused") if account.overage == AccountOverage::Unknown => {
            Some("unchecked")
        }
        _ => None,
    }
}

fn stored_role_terminal(
    store: &Store,
    role: Option<&AdapterRole>,
) -> Result<Option<TerminalRecord>> {
    role.filter(|role| role.terminal_id.is_some())
        .map(|role| super::roles::role_terminal(store, role))
        .transpose()
}

fn stored_launch_cwd(
    service: &Service,
    store: &Store,
    project: &str,
    role: Option<&AdapterRole>,
    terminal: Option<&TerminalRecord>,
) -> Result<ade_platform::CanonicalPath> {
    let cwd = if let Some(row) = terminal {
        if row.project_id.as_deref() != Some(project)
            || role
                .and_then(|role| role.worktree_id.as_ref())
                .is_some_and(|id| row.worktree_id.as_ref() != Some(id))
        {
            return Err(changed());
        }
        super::roles::role_cwd(row)
    } else if let Some(id) = role.and_then(|role| role.worktree_id.as_ref()) {
        Cwd::Worktree {
            worktree_id: id.clone(),
        }
    } else {
        super::roles::project_cwd(project)
    };
    let location = super::roles::role_location(service, store, project, &cwd)?;
    if terminal.is_some_and(|row| row.cwd_canonical != location.cwd) {
        return Err(changed());
    }
    Ok(location.cwd)
}

/// `account_chosen_by` of an account that the plan chose.
const BY_PLAN: &str = "plan";

/// Who chose the account that the agent runs on (pick.md, "Who chose the account of a running
/// agent"). `None`: nobody did, or another agent or a command line session named it.
fn account_chosen_by(
    store: &Store,
    role: &str,
    account: &AccountBinding,
    stay: &AccountStay,
) -> Result<Option<&'static str>> {
    let choice = store.role_choice(role).map_err(store_failure)?;
    let person =
        choice.is_some_and(|(client, id)| client == account.client && id == account.account_id);
    Ok(if person {
        Some("person")
    } else {
        stay.decision.is_some().then_some(BY_PLAN)
    })
}

/// Whether the role came back to `account` before the announced reset of the limit that it left
/// it on, which only a reading that proves an early reset lets it do (accounts.md 5.3, check 2).
fn came_back_early(
    store: &Store,
    terminal: &str,
    account: &str,
    before: u64,
    back: i64,
) -> Result<bool> {
    let last = store.last_generation_on(terminal, account, before);
    let Some(left) = last.map_err(store_failure)? else {
        return Ok(false);
    };
    let stop = store
        .claude_generation(terminal, left)
        .map_err(store_failure)?
        .and_then(|row| row.binding.gate_stop);
    let reset = stop.and_then(|stop| parse_limit_timestamp(stop.resets_at.as_deref()?));
    Ok(reset.is_some_and(|reset| back < reset))
}

/// The last switch of the role's account, while it still explains the agent: a finished one as
/// long as the role stays on the account it went to, a failed one until the next launch.
fn switch_outcome(
    store: &Store,
    role: &AdapterRole,
    terminal: &str,
    stay: &AccountStay,
) -> Result<Option<serde_json::Value>> {
    use crate::wire::{
        accounts::{LimitGateKind, MoveState},
        agents::AdapterHandoverPhase,
    };

    let moved = store.latest_account_move(terminal).map_err(store_failure)?;
    let handover = role.handover.as_ref().filter(|row| {
        row.from.account_id != row.to.account_id
            && matches!(
                row.phase,
                AdapterHandoverPhase::Done | AdapterHandoverPhase::Failed
            )
    });
    let (id, from, to, source, transition, done, failure, ended) = match (moved.as_ref(), handover)
    {
        (moved, Some(row))
            if moved.is_none_or(|moved| {
                row.ended_at
                    .as_deref()
                    .is_some_and(|at| at >= crate::supervisor::timestamp(moved.updated_at).as_str())
            }) =>
        {
            (
                row.id.as_str(),
                row.from.account_id.as_deref(),
                row.to.account_id.as_deref(),
                row.from.generation,
                "handover",
                row.phase == AdapterHandoverPhase::Done,
                None,
                row.ended_at.clone(),
            )
        }
        (Some(row), _) => (
            row.move_id.as_str(),
            Some(row.from_account_id.as_str()),
            Some(row.to_account_id.as_str()),
            row.generation,
            "resume",
            row.state == MoveState::Done,
            row.outcome.map(|outcome| json!(outcome)),
            row.finished_at.map(crate::supervisor::timestamp),
        ),
        _ => return Ok(None),
    };
    let early = match (to, ended.as_deref().and_then(parse_limit_timestamp)) {
        (Some(to), Some(back)) if done => came_back_early(store, terminal, to, source, back)?,
        _ => false,
    };
    let explains = if done {
        stay.after == source
    } else {
        ended.is_none_or(|at| crate::supervisor::timestamp(stay.launched_at) <= at)
    };
    if !explains {
        return Ok(None);
    }
    let share = store
        .claude_generation(terminal, source)
        .map_err(store_failure)?
        .and_then(|row| row.binding.gate_stop)
        .filter(|gate| {
            matches!(
                gate.gate,
                LimitGateKind::ProjectShare | LimitGateKind::FiveHourShare
            )
        })
        .and_then(|gate| gate.percent);
    let mut outcome = json!({
        "id": id, "from_account_id": from, "to_account_id": to, "transition": transition,
        "done": done, "share_percent": share, "failure": failure,
    });
    if early {
        outcome["early_return"] = json!(true);
    }
    if done
        && transition == "handover"
        && let Some(change) = other_model::of_handover(store, id)?
    {
        outcome["model"] = change;
    }
    Ok(Some(outcome))
}

/// A read-only hint for a new start. Never change the chosen client on resume.
pub(super) fn start_hint(
    service: &Service,
    db: &SharedStore,
    project: &str,
    key: &str,
    client: AccountClient,
) -> Result<Option<String>> {
    let (plan, role, cwd, chosen) = {
        let store = db.lock().expect("store poisoned");
        let role = store
            .roles(Some(project), false)
            .map_err(store_failure)?
            .into_iter()
            .find(|role| role.key == key);
        let Some(plan) = read(&store, project)? else {
            let (id, _) = crate::accounts::select(
                &store,
                &ResolveArgs {
                    project_id: Some(project.into()),
                    role_id: role.map(|r| r.id),
                    client,
                    account_id: None,
                },
            )?;
            return Ok(Some(id));
        };
        let terminal = stored_role_terminal(&store, role.as_ref())?;
        let cwd = stored_launch_cwd(service, &store, project, role.as_ref(), terminal.as_ref())?;
        let chosen = (role.as_ref()).map(|role| chosen_client(&store, role));
        (plan, role, cwd, chosen.transpose()?.flatten())
    };
    let kind = role.as_ref().map_or_else(
        || match ControlSet::for_owner_key(key) {
            ControlSet::Pm | ControlSet::Lead | ControlSet::Duty => Kind::Standing,
            _ => Kind::Implementation,
        },
        kind,
    );
    let unbound = role.as_ref().is_none_or(|r| r.session.is_none());
    let request = named_start(project, kind, unbound, Asks::within(chosen));
    let (policy, mut criteria) = prepare(
        service,
        db,
        plan,
        request,
        None,
        cwd.as_path(),
        Scan {
            excluded: BTreeSet::new(),
            refresh: false,
            passive_catalogue: false,
            own: None,
            proven: None,
            asker: Asker::Person,
            limit_offers: gate::Gates::Strict,
            new_agent: false,
            new_project: false,
        },
    )?;
    let store = db.lock().expect("store poisoned");
    let inputs = criteria.inputs_now(&store)?;
    let evaluate = |criteria: &Criteria| -> Result<Decision> {
        criteria.evaluate(&store, &policy, inputs.clone(), None, None)
    };
    // The account a start by the person would take (`Criteria::or_unasked`).
    let mut decision = evaluate(&criteria)?;
    if matches!(decision.outcome, pick::Outcome::Refused { .. }) {
        let refused = (decision, inputs.at);
        decision = criteria.or_unasked(service, &store, &Asker::Person, refused, evaluate)?;
    }
    Ok(match decision.outcome {
        pick::Outcome::Selected(selected) if selected.tuple.client == client => {
            Some(selected.account_id)
        }
        _ => None,
    })
}
