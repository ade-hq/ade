//! "No extra charges" from right before the one question of a restore (accounts.md 4.4).
//!
//! A question without an answer marks that word in the store as not confirmed if the client fails
//! at once, and leaves it alone if the client hangs. The agents of the window come back or stay
//! down by the word as it was, so that both silences end alike. It lives in memory, for this one
//! restore, and never goes back into the store.
//!
//! Once the vendor has given its word, a person's "none" does not stand in for it when it no longer
//! holds. A person's "possible" goes before it, also when it is given while the account is asked.

use std::{collections::HashMap, sync::Mutex};

use super::{
    claude_usage::ProgramFile,
    extra_usage::{Observation, SignInScope},
    sign_in_mark::Mark,
};
use crate::{
    store::AccountRecord,
    supervisor::Service,
    wire::{
        accounts::{AccountClient, AccountKind, AccountOverage, LimitVerdict, Payer},
        usage::UsageNoneWhy,
    },
};

#[derive(Default)]
pub(crate) struct RestoreProofs(Mutex<HashMap<String, Asked>>);

/// An account that this restore has asked.
struct Asked {
    /// The vendor's word on charges that was stored before the question, if there was one.
    before: Option<Observation>,
    said_off: Option<SaidOff>,
}

/// The vendor's own word that nothing is charged past the plan, and what it was given for.
struct SaidOff {
    word: Observation,
    row: AccountRecord,
    /// The files of the sign-in and the installed client, unless one of them is newer than the word.
    given_for: Option<(Mark, ProgramFile)>,
}

fn person_says_possible(row: &AccountRecord) -> bool {
    row.charges.person(&row.account) == AccountOverage::Possible
}

impl Service {
    /// Right before the question. It reads files, so the store is not held.
    pub(super) fn keep_word_on_charges(&self, row: AccountRecord, at: i64) {
        if row.account.client != AccountClient::ClaudeCode
            || row.account.kind != AccountKind::Subscription
        {
            return;
        }
        let before = row.charges.evidence.program;
        let said_off = row
            .vendor_off(at)
            .filter(|_| !row.charges.contradicted)
            .map(|word| SaidOff {
                word,
                given_for: ProgramFile::installed(&self.platform)
                    .filter(|program| program.unchanged_since(word.at))
                    .map(|program| (self.sign_in_mark(&row), program))
                    .filter(|(mark, _)| mark.unchanged_since(word.at)),
                row: row.clone(),
            });
        #[cfg(test)]
        crate::probe_1108_causes::record(
            "proof.capture",
            format_args!(
                "account={} offered={} scoped={}",
                row.account.id,
                said_off.is_some(),
                said_off
                    .as_ref()
                    .is_some_and(|word| word.given_for.is_some())
            ),
        );
        let mut proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        proofs.insert(row.account.id, Asked { before, said_off });
    }

    /// The restore is over.
    pub(crate) fn drop_words_on_charges(&self) {
        let mut proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        proofs.clear();
    }

    /// The limit of an account for an agent that a restore brings back: the start verdict, and when a
    /// full one resets. Where this restore has asked, the start reserve goes by the word that the gate
    /// goes by, so that both silences end alike here too. That word reads files while the store is
    /// held, so it is looked at only where the reserve decides.
    pub(crate) fn start_limit_at_restore(
        &self,
        row: &AccountRecord,
        at: i64,
    ) -> (LimitVerdict, Option<i64>) {
        let stored = (
            self.start_verdict_at(row, at),
            self.start_closed_until(row, at),
        );
        let (limits, reading) = (&self.accounts.limits, row.account.limits.as_ref());
        let by = |proved_off| {
            (
                limits.start_verdict_at(reading, at, proved_off),
                reading.and_then(|reading| limits.closed_until(reading, proved_off)),
            )
        };
        if by(true) == by(false) {
            return stored;
        }
        self.word_still_holds(row, at).map_or(stored, by)
    }

    /// Whether the vendor's word says now that nothing is charged. `None`: this restore has not
    /// asked the account, the vendor has given no word at all, or it has given a new one since the
    /// question, so the ordinary rule decides. A new word is still fresh here, and passes neither
    /// the person's "possible" nor an earlier charge on this sign-in.
    pub(super) fn word_still_holds(&self, row: &AccountRecord, at: i64) -> Option<bool> {
        let proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        let asked = proofs.get(&row.account.id)?;
        let fresh_ms = self.accounts.limits.fresh_ms;
        let stored = row.charges.evidence.program;
        if let Some(stored) = stored
            && asked.before.is_none_or(|before| stored.at > before.at)
        {
            let counts = stored.fresh(at, fresh_ms)
                && !row.charges.contradicted
                && !person_says_possible(row);
            return (!counts).then_some(false);
        }
        asked.before?;
        let Some(SaidOff {
            word,
            row: then,
            given_for,
        }) = &asked.said_off
        else {
            return Some(false);
        };
        let same_word = stored.is_some_and(|stored| {
            // Unreadable answers and other reasons take the word away as well, and are no silence.
            let silent = row.limit_failure.is_some_and(|(why, _)| {
                matches!(
                    why,
                    UsageNoneWhy::ClaudeNoAnswer | UsageNoneWhy::ClaudeProbeFailed
                )
            });
            let failed = row.limit_failure != then.limit_failure;
            stored.without_confirmation() == word.without_confirmation()
                && (silent || stored == *word && !failed)
        });
        Some(
            same_word
                && word.fresh(at, fresh_ms)
                && !row.charges.contradicted
                && !person_says_possible(row)
                && row.account.kind == then.account.kind
                && row.account.payer() == Payer::Plan
                && row.file_id == then.file_id
                && row.canonical == then.canonical
                && SignInScope::of(&row.account.sign_in)
                    .is_some_and(|scope| Some(scope) == SignInScope::of(&then.account.sign_in))
                && self.accounts.proofs.denied(row).is_none()
                && given_for.as_ref().is_some_and(|(mark, program)| {
                    mark.is_still(&self.sign_in_mark(row))
                        && ProgramFile::installed(&self.platform).as_ref() == Some(program)
                }),
        )
    }
}
