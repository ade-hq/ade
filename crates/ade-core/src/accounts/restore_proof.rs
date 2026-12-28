//! "No extra charges" from right before the one question of a restore (accounts.md 4.4).
//!
//! A question without an answer marks that word in the store as not confirmed if the client fails
//! at once, and leaves it alone if the client hangs. The agents of the window come back or stay
//! down by the word as it was, so that both silences end alike. It lives in memory, for this one
//! restore, and never goes back into the store.

use std::{collections::HashMap, sync::Mutex};

use super::{
    claude_usage::ProgramFile,
    extra_usage::{Observation, ProgramAnswer, SignInScope},
    sign_in_mark::Mark,
};
use crate::{
    store::AccountRecord,
    supervisor::Service,
    wire::{
        accounts::{AccountClient, AccountKind, ExtraChargeSource, Payer, SignInState},
        usage::UsageNoneWhy,
    },
};

#[derive(Default)]
pub(crate) struct RestoreProofs(Mutex<HashMap<String, SaidOff>>);

/// The vendor's own word that nothing is charged past the plan, and what it was given for.
struct SaidOff {
    word: Observation,
    row: AccountRecord,
    /// The files of the sign-in and the installed client, unless one of them is newer than the word.
    given_for: Option<(Mark, ProgramFile)>,
}

/// A person's answer and the credits of Codex are no such word.
fn said_off(service: &Service, row: &AccountRecord, at: i64) -> Option<Observation> {
    let account = &row.account;
    if account.client != AccountClient::ClaudeCode
        || account.kind != AccountKind::Subscription
        || account.payer() != Payer::Plan
        || account.sign_in.state != SignInState::SignedIn
        || account.sign_in.method.as_deref() != Some("claude.ai")
        || row.charges.contradicted
    {
        return None;
    }
    row.charges.evidence.program.filter(|word| {
        word.source == ExtraChargeSource::ClaudeUsage
            && word.answer == ProgramAnswer::None
            && word.fresh(at, service.accounts.limits.fresh_ms)
    })
}

impl Service {
    /// Right before the question.
    pub(super) fn keep_word_on_charges(&self, row: &AccountRecord, at: i64) {
        let kept = said_off(self, row, at).map(|word| SaidOff {
            word,
            row: row.clone(),
            given_for: ProgramFile::installed(&self.platform)
                .filter(|program| program.unchanged_since(word.at))
                .map(|program| (self.sign_in_mark(row), program))
                .filter(|(mark, _)| mark.unchanged_since(word.at)),
        });
        let mut proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        match kept {
            Some(kept) => proofs.insert(row.account.id.clone(), kept),
            None => proofs.remove(&row.account.id),
        };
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

    /// Whether that word still says now that nothing is charged. `None`: there was none, or the
    /// question has brought a newer one, so the store decides.
    pub(super) fn word_still_holds(&self, row: &AccountRecord, at: i64) -> Option<bool> {
        let proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        let kept = proofs.get(&row.account.id)?;
        let word = kept.word;
        let stored = row.charges.evidence.program;
        if stored.is_some_and(|stored| stored.at > word.at) {
            return None;
        }
        let same_word = stored.is_some_and(|stored| {
            // Unreadable answers and other reasons take the word away as well, and are no silence.
            let silent = row.limit_failure.is_some_and(|(why, _)| {
                matches!(
                    why,
                    UsageNoneWhy::ClaudeNoAnswer | UsageNoneWhy::ClaudeProbeFailed
                )
            });
            let failed = row.limit_failure != kept.row.limit_failure;
            stored.without_confirmation() == word.without_confirmation()
                && (silent || stored == word && !failed)
        });
        Some(
            same_word
                && word.fresh(at, self.accounts.limits.fresh_ms)
                && !row.charges.contradicted
                && row.account.kind == kept.row.account.kind
                && row.account.payer() == Payer::Plan
                && row.file_id == kept.row.file_id
                && row.canonical == kept.row.canonical
                && SignInScope::of(&row.account.sign_in)
                    .is_some_and(|scope| Some(scope) == SignInScope::of(&kept.row.account.sign_in))
                && self.accounts.proofs.denied(row).is_none()
                && kept.given_for.as_ref().is_some_and(|(mark, program)| {
                    mark.is_still(&self.sign_in_mark(row))
                        && ProgramFile::installed(&self.platform).as_ref() == Some(program)
                }),
        )
    }
}
