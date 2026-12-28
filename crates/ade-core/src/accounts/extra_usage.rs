use std::{
    cell::Cell,
    sync::{Weak, mpsc},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    store::AccountRecord,
    supervisor::timestamp,
    supervisor::{Service, now},
    wire::accounts::{
        Account, AccountClient, AccountKind, AccountOverage, AccountSignIn, ChargeRecheckReason,
        CodexCredits, CodexTopUp, ExtraChargeSource, ExtraCharges, LastKnownExtraCharges,
        SignInState,
    },
};

pub(crate) const DEFAULT_FRESH_MS: i64 = 300_000;
const PRESSED_CHARGE_WAIT: Duration = Duration::from_secs(5);

/// The seconds that one press of a person may still spend on questions about limits and extra
/// charges, however many accounts it asks and however often it chooses. Only the waiting counts.
pub(crate) struct PressedWait {
    left: Cell<Duration>,
    gate_read: Cell<Option<(String, PressedLimitAnswer)>>,
}

#[derive(Default)]
pub(crate) struct PressedLimitAnswer {
    pub(crate) fresh: Option<String>,
    pub(crate) proof: Option<super::agy_usage::Proof>,
}

impl Default for PressedWait {
    fn default() -> Self {
        Self {
            left: Cell::new(PRESSED_CHARGE_WAIT),
            gate_read: Cell::new(None),
        }
    }
}

impl PressedWait {
    pub(crate) fn is_spent(&self) -> bool {
        self.left.get().is_zero()
    }

    pub(crate) fn deadline(&self) -> Instant {
        Instant::now() + self.left.get()
    }

    /// The time of the reading that this question brought, if one came in what is left.
    pub(crate) fn ask(&self, service: &Service, account: String) -> Option<String> {
        let answer = self.ask_with_proof(service, account.clone());
        let fresh = answer.fresh.clone();
        self.gate_read.set(Some((account, answer)));
        fresh
    }

    /// The start gate returns only whether it asked. Keep its answer with the press for the launch.
    pub(crate) fn take_gate_read(&self, account: &str) -> Option<PressedLimitAnswer> {
        let (asked, answer) = self.gate_read.take()?;
        (asked == account).then_some(answer)
    }

    pub(crate) fn ask_with_proof(&self, service: &Service, account: String) -> PressedLimitAnswer {
        self.with_time(|until| service.wait_for_pressed_charge_reading(account, until))
            .unwrap_or_default()
    }

    pub(crate) fn with_time<T>(&self, run: impl FnOnce(Instant) -> T) -> T {
        let (left, began) = (self.left.get(), Instant::now());
        let result = run(began + left);
        self.left.set(left.saturating_sub(began.elapsed()));
        result
    }
}

pub(crate) fn chatgpt_sign_in(sign_in: &AccountSignIn) -> bool {
    sign_in.state == SignInState::SignedIn && sign_in.method.as_deref() == Some("chatgpt")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProgramAnswer {
    Possible,
    None,
    ZeroCredits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Observation {
    pub(crate) source: ExtraChargeSource,
    pub(crate) answer: ProgramAnswer,
    pub(crate) at: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unconfirmed: bool,
}

impl Observation {
    pub(super) fn antigravity_credits_on(at: i64) -> Self {
        Self {
            source: ExtraChargeSource::AntigravitySettings,
            ..Self::claude(true, at)
        }
    }

    pub(super) fn claude(enabled: bool, at: i64) -> Self {
        Self {
            source: ExtraChargeSource::ClaudeUsage,
            answer: if enabled {
                ProgramAnswer::Possible
            } else {
                ProgramAnswer::None
            },
            at,
            unconfirmed: false,
        }
    }

    pub(super) fn codex(credits: &CodexCredits, at: i64) -> Option<Self> {
        let balance = credits.balance.as_ref().and_then(|value| value.as_f64());
        let answer = if credits.has_credits == Some(true)
            || credits.unlimited == Some(true)
            || balance.is_some_and(|amount| amount > 0.0)
        {
            ProgramAnswer::Possible
        } else if credits.has_credits == Some(false)
            && credits.unlimited == Some(false)
            && balance == Some(0.0)
        {
            ProgramAnswer::ZeroCredits
        } else {
            return None;
        };
        Some(Self {
            source: ExtraChargeSource::CodexCredits,
            answer,
            at,
            unconfirmed: false,
        })
    }

    fn fresh(self, at: i64, fresh_ms: i64) -> bool {
        !self.unconfirmed && (0..=fresh_ms).contains(&at.saturating_sub(self.at))
    }

    pub(crate) fn without_confirmation(mut self) -> Self {
        self.unconfirmed = true;
        self
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SignInScope {
    method: Option<String>,
    identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
}

impl SignInScope {
    fn of(sign_in: &AccountSignIn) -> Option<Self> {
        (sign_in.state == SignInState::SignedIn).then(|| Self {
            method: sign_in.method.clone(),
            identity: sign_in.identity.clone(),
            plan: None,
        })
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub(crate) program: Option<Observation>,
    sign_in: Option<SignInScope>,
    /// The saved answer no longer applies, even when the recorded sign-in has not changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    codex_scope_broken: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recheck_reason: Option<ChargeRecheckReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recovery_wait: Option<RecoveryWait>,
}

/// One retry schedule for all recoveries on this account and sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecoveryWait {
    pub(crate) home: ade_platform::CanonicalPath,
    pub(crate) file_id: ade_platform::FileId,
    pub(crate) started_at: i64,
    pub(crate) asked_at: i64,
    pub(crate) next_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) floor_until: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) notified: bool,
}

impl Evidence {
    pub(crate) fn store_program_answer(&mut self, observation: Option<Observation>) {
        if !self.codex_scope_broken
            && observation.is_some_and(|one| {
                !one.unconfirmed
                    && matches!(one.answer, ProgramAnswer::None | ProgramAnswer::Possible)
            })
        {
            self.recheck_reason = None;
        }
        self.program = observation;
    }
}

#[cfg(test)]
mod recheck_reason {
    use super::*;

    #[test]
    fn an_unconfirmed_program_read_keeps_the_recheck_reason() {
        let reason = Some(ChargeRecheckReason::SignInChanged);
        let mut evidence = Evidence {
            recheck_reason: reason,
            ..Evidence::default()
        };
        let answer = Observation::claude(false, 1);
        for observation in [None, Some(answer.without_confirmation())] {
            evidence.store_program_answer(observation);
            assert_eq!(
                evidence.recheck_reason, reason,
                "silence or an unconfirmed program answer must keep the charge recheck reason"
            );
        }

        evidence.store_program_answer(Some(answer));
        assert_eq!(
            evidence.recheck_reason, None,
            "a confirmed program answer must clear the charge recheck reason"
        );
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Answers {
    /// The separately stored answer, when a program observation changed what the account shows.
    pub(crate) person: Option<AccountOverage>,
    pub(crate) evidence: Evidence,
    pub(crate) codex_top_up: Option<CodexTopUp>,
    pub(crate) contradicted: bool,
}

impl Answers {
    pub(crate) fn person(&self, account: &Account) -> AccountOverage {
        self.person.unwrap_or(account.overage)
    }

    pub(crate) fn set_person(&mut self, account: &mut Account, answer: AccountOverage) {
        self.person = Some(answer);
        self.evidence.recheck_reason = None;
        if account.client == AccountClient::Codex {
            self.reopen_codex_scope(account);
            self.codex_top_up = (answer == AccountOverage::None).then_some(CodexTopUp::Off);
        }
    }

    pub(crate) fn set_codex_top_up(&mut self, account: &Account, answer: CodexTopUp) {
        if (self.evidence.codex_scope_broken || answer == CodexTopUp::DontKnow)
            && self.person(account) == AccountOverage::None
        {
            self.person = Some(AccountOverage::Unknown);
        }
        self.reopen_codex_scope(account);
        self.codex_top_up = Some(answer);
        self.evidence.recheck_reason = None;
    }

    fn reopen_codex_scope(&mut self, account: &Account) {
        if std::mem::take(&mut self.evidence.codex_scope_broken) {
            self.evidence.sign_in = SignInScope::of(&account.sign_in).map(|mut scope| {
                scope.plan.clone_from(&account.sign_in.plan);
                scope
            });
        }
    }

    pub(crate) fn codex_scope_broken(&self) -> bool {
        self.evidence.codex_scope_broken
    }

    pub(crate) fn break_codex_scope(&mut self, account: &Account) {
        if self.retires_person_answer(account, true) {
            self.evidence.recheck_reason = Some(ChargeRecheckReason::SignInChanged);
        }
        self.reset_sign_in(account, false);
        self.evidence.sign_in = None;
        self.evidence.codex_scope_broken = true;
    }

    /// Keep the last definite sign-in across a silent check, which may still clear the quota.
    pub(crate) fn observe_sign_in(
        &mut self,
        account: &Account,
        observed: &AccountSignIn,
        silent: bool,
        replaced: bool,
    ) {
        let claude = account.client == AccountClient::ClaudeCode;
        let codex = account.client == AccountClient::Codex;
        if !matches!(
            account.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) {
            return;
        }
        let previous = self
            .evidence
            .sign_in
            .take()
            .or_else(|| SignInScope::of(&account.sign_in))
            .or_else(|| {
                // Preserve a known break if a later status command gives no answer.
                (claude
                    && matches!(
                        account.sign_in.state,
                        SignInState::SignedOut | SignInState::Expired
                    ))
                .then(SignInScope::default)
            });
        if silent && !replaced {
            self.evidence.sign_in = previous;
            return;
        }
        if !replaced && codex && self.evidence.codex_scope_broken && !chatgpt_sign_in(observed) {
            return;
        }
        if !replaced && codex && observed.state == SignInState::Expired {
            // A later unnamed sign-in cannot establish that the subscription is the same.
            self.evidence.sign_in = Some(previous.unwrap_or_default());
            self.evidence.program = self.evidence.program.map(Observation::without_confirmation);
            return;
        }
        let mut current =
            SignInScope::of(observed).or_else(|| (claude && replaced).then(SignInScope::default));
        let unidentified_return = codex
            && account.sign_in.state != SignInState::SignedIn
            && previous
                .as_ref()
                .is_some_and(|scope| scope.identity.is_none())
            && current.is_some();
        let previous_plan = previous
            .as_ref()
            .and_then(|scope| scope.plan.as_ref())
            .or(account.sign_in.plan.as_ref());
        let changed_plan = codex
            && previous_plan
                .zip(observed.plan.as_ref())
                .is_some_and(|(previous, current)| previous != current);
        let changed_identity = previous.as_ref().is_some_and(|previous| {
            current.as_ref().is_none_or(|current| {
                previous.method != current.method || previous.identity != current.identity
            })
        });
        let was_broken = std::mem::take(&mut self.evidence.codex_scope_broken);
        let changed = replaced
            || was_broken
            || unidentified_return
            || changed_plan
            || changed_identity
            || matches!(
                observed.state,
                SignInState::SignedOut | SignInState::Expired
            );
        if changed {
            // A key, sign-out or expiry already stops a Claude plan start. Retract
            // the person's no when a new subscription sign-in can use it again.
            let resets_person = !claude
                || current
                    .as_ref()
                    .is_some_and(|scope| scope.method.as_deref() == Some("claude.ai"));
            if self.retires_person_answer(account, resets_person) {
                self.evidence.recheck_reason = Some(
                    if changed_plan
                        && !changed_identity
                        && !was_broken
                        && !unidentified_return
                        && !replaced
                    {
                        ChargeRecheckReason::PlanChanged
                    } else {
                        ChargeRecheckReason::SignInChanged
                    },
                );
            }
            self.reset_sign_in(account, resets_person);
        }
        if codex && let Some(scope) = &mut current {
            scope.plan = observed.plan.clone();
            if !changed && scope.plan.is_none() {
                scope.plan = previous_plan.cloned();
            }
        }
        self.evidence.sign_in = current;
    }

    fn retires_person_answer(&self, account: &Account, resets_person: bool) -> bool {
        let answer = self.person(account);
        answer != AccountOverage::Possible
            && (resets_person && answer == AccountOverage::None
                || matches!(self.codex_top_up, Some(CodexTopUp::Off | CodexTopUp::On)))
    }

    fn reset_sign_in(&mut self, account: &Account, resets_person: bool) {
        if resets_person && self.person(account) == AccountOverage::None {
            self.person = Some(AccountOverage::Unknown);
        }
        self.codex_top_up = None;
        self.contradicted = false;
        self.evidence.program = None;
        self.evidence.recovery_wait = None;
    }

    fn program_overage(&self, answer: ProgramAnswer) -> Option<AccountOverage> {
        match answer {
            ProgramAnswer::Possible => Some(AccountOverage::Possible),
            ProgramAnswer::None => Some(AccountOverage::None),
            ProgramAnswer::ZeroCredits => {
                (self.codex_top_up == Some(CodexTopUp::Off)).then_some(AccountOverage::None)
            }
        }
    }

    /// Display only: the last program answer, including an expired one. The failure flag lets
    /// read-only plan summaries leave out an account whose last check did not confirm its answer.
    pub(crate) fn last_known_extra_charges(&self) -> Option<LastKnownExtraCharges> {
        if self.evidence.codex_scope_broken {
            return None;
        }
        let observation = self.evidence.program?;
        Some(LastKnownExtraCharges {
            overage: self.program_overage(observation.answer)?,
            source: observation.source,
            checked_at: timestamp(observation.at),
            check_failed: observation.unconfirmed,
        })
    }

    pub(crate) fn reconcile(&self, account: &mut Account, at: i64, fresh_ms: i64) {
        let person = self.person(account);
        let broken = self.evidence.codex_scope_broken;
        let observation = self.evidence.program.filter(|one| one.fresh(at, fresh_ms));
        let program_answer = observation.and_then(|one| self.program_overage(one.answer));
        let (answer, source) = if broken {
            (AccountOverage::Unknown, None)
        } else if account.kind != AccountKind::Subscription {
            (person, None)
        } else if person == AccountOverage::Possible || self.codex_top_up == Some(CodexTopUp::On) {
            (AccountOverage::Possible, Some(ExtraChargeSource::Person))
        } else if let Some(answer) = program_answer {
            (answer, observation.map(|one| one.source))
        } else if self.contradicted {
            match self.evidence.program {
                Some(one) if one.answer != ProgramAnswer::Possible => {
                    (AccountOverage::Unknown, None)
                }
                one => (AccountOverage::Possible, one.map(|answer| answer.source)),
            }
        } else {
            (
                person,
                (person != AccountOverage::Unknown).then_some(ExtraChargeSource::Person),
            )
        };
        let ask_codex_top_up = answer == AccountOverage::Unknown
            && self.codex_top_up.is_none()
            && observation.is_some_and(|one| one.answer == ProgramAnswer::ZeroCredits);
        account.overage = answer;
        let last_known = self.last_known_extra_charges();
        let recheck_reason = self.evidence.recheck_reason.filter(|_| {
            answer == AccountOverage::Unknown
                && !broken
                && self.evidence.sign_in.as_ref().is_some_and(|scope| {
                    matches!(scope.method.as_deref(), Some("chatgpt" | "claude.ai"))
                })
        });
        account.extra_charges = (source.is_some()
            || last_known.is_some()
            || ask_codex_top_up
            || self.codex_top_up.is_some()
            || recheck_reason.is_some())
        .then(|| ExtraCharges {
            source,
            checked_at: observation
                .filter(|one| Some(one.source) == source)
                .map(|one| timestamp(one.at)),
            ask_codex_top_up,
            codex_top_up: self.codex_top_up,
            last_known,
            recheck_reason,
        });
    }
}

impl Service {
    /// `wait`: what is left of the press. Without one, this question is the press's only one.
    pub(super) fn read_limits_for_press(
        &self,
        id: &str,
        wait: Option<&PressedWait>,
    ) -> Option<String> {
        match wait {
            Some(wait) => wait.ask(self, id.into()),
            None => PressedWait::default().ask(self, id.into()),
        }
    }

    /// The pressed start can stop waiting without cancelling the account's ordinary quota probe.
    /// That probe owns the same per-account interval and locks as an explicit account check.
    fn wait_for_pressed_charge_reading(
        &self,
        id: String,
        until: Instant,
    ) -> Option<PressedLimitAnswer> {
        let service = self.self_weak.get().and_then(Weak::upgrade)?;
        let runtime = self.runtime_handle.get()?;
        let (done, replied) = mpsc::sync_channel(1);
        runtime.spawn_blocking(move || {
            let answer = if Instant::now() < until {
                service.read_pressed_limits(&id).ok()
            } else {
                None
            };
            let _ = done.send(answer);
        });
        replied
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .ok()
            .flatten()
    }

    /// Reuse the quota read and its per-account interval when the money evidence needs renewal.
    /// Callers do this before committing a launch, outside the store lock.
    pub(crate) fn extra_charges_need_reading(&self, account: &AccountRecord) -> bool {
        account.account.kind == AccountKind::Subscription
            && match account.account.client {
                AccountClient::Antigravity => {
                    account.charges.person(&account.account) == AccountOverage::None
                        && account.charges.evidence.program.is_some_and(|one| {
                            one.source == ExtraChargeSource::AntigravitySettings
                                && one.answer == ProgramAnswer::Possible
                        })
                }
                AccountClient::ClaudeCode | AccountClient::Codex => !account
                    .charges
                    .evidence
                    .program
                    .is_some_and(|one| one.fresh(now(), self.accounts.limits.fresh_ms)),
                _ => false,
            }
    }
}
