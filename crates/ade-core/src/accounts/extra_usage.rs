use serde::{Deserialize, Serialize};

use crate::{
    store::AccountRecord,
    supervisor::timestamp,
    supervisor::{Service, now},
    wire::accounts::{
        Account, AccountClient, AccountKind, AccountOverage, CodexCredits, CodexTopUp,
        ExtraChargeSource, ExtraCharges,
    },
};

pub(crate) const DEFAULT_FRESH_MS: i64 = 300_000;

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
}

impl Observation {
    pub(super) fn claude(enabled: bool, at: i64) -> Self {
        Self {
            source: ExtraChargeSource::ClaudeUsage,
            answer: if enabled {
                ProgramAnswer::Possible
            } else {
                ProgramAnswer::None
            },
            at,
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
        })
    }

    fn fresh(self, at: i64, fresh_ms: i64) -> bool {
        (0..=fresh_ms).contains(&at.saturating_sub(self.at))
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Answers {
    /// The separately stored answer, when a program observation changed what the account shows.
    pub(crate) person: Option<AccountOverage>,
    pub(crate) program: Option<Observation>,
    pub(crate) codex_top_up: Option<CodexTopUp>,
    pub(crate) contradicted: bool,
}

impl Answers {
    pub(crate) fn person(&self, account: &Account) -> AccountOverage {
        self.person.unwrap_or(account.overage)
    }

    pub(crate) fn set_person(&mut self, account: &mut Account, answer: AccountOverage) {
        self.person = Some(answer);
        if account.client == AccountClient::Codex && answer == AccountOverage::None {
            self.codex_top_up = Some(CodexTopUp::Off);
        }
    }

    pub(crate) fn reset_sign_in(&mut self, account: &Account) {
        if account.client == AccountClient::Codex && self.person(account) == AccountOverage::None {
            self.person = Some(AccountOverage::Unknown);
        }
        self.codex_top_up = None;
        self.contradicted = false;
        self.program = None;
    }

    pub(crate) fn reconcile(&self, account: &mut Account, at: i64, fresh_ms: i64) {
        let person = self.person(account);
        let observation = self.program.filter(|one| one.fresh(at, fresh_ms));
        let program_answer = observation.and_then(|one| match one.answer {
            ProgramAnswer::Possible => Some(AccountOverage::Possible),
            ProgramAnswer::None => Some(AccountOverage::None),
            ProgramAnswer::ZeroCredits => {
                (self.codex_top_up == Some(CodexTopUp::Off)).then_some(AccountOverage::None)
            }
        });
        let (answer, source) = if account.kind != AccountKind::Subscription {
            (person, None)
        } else if person == AccountOverage::Possible || self.codex_top_up == Some(CodexTopUp::On) {
            (AccountOverage::Possible, Some(ExtraChargeSource::Person))
        } else if let Some(answer) = program_answer {
            (answer, observation.map(|one| one.source))
        } else if self.contradicted {
            (AccountOverage::Possible, self.program.map(|one| one.source))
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
        account.extra_charges = (source.is_some()
            || ask_codex_top_up
            || self.codex_top_up.is_some())
        .then(|| ExtraCharges {
            source,
            checked_at: observation
                .filter(|one| Some(one.source) == source)
                .map(|one| timestamp(one.at)),
            ask_codex_top_up,
            codex_top_up: self.codex_top_up,
        });
    }
}

impl Service {
    /// Reuse the quota read and its per-account interval when the money evidence needs renewal.
    /// Callers do this before committing a launch, outside the store lock.
    pub(crate) fn extra_charges_need_reading(&self, account: &AccountRecord) -> bool {
        account.account.kind == AccountKind::Subscription
            && matches!(
                account.account.client,
                AccountClient::ClaudeCode | AccountClient::Codex
            )
            && !account
                .charges
                .program
                .is_some_and(|one| one.fresh(now(), self.accounts.limits.fresh_ms))
    }
}
