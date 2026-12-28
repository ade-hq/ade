//! "No extra charges" from before a restore or a Codex start after a stop (accounts.md 4.4).
//!
//! A question without an answer marks that word in the store as not confirmed if the client fails
//! at once, and leaves it alone if the client hangs. The agents of the window come back or stay
//! down by the word as it was, so that both silences end alike. It lives in memory, for this one
//! restore, and never goes back into the store. An agent can carry the same Codex evidence
//! from its own unanswered question to admission.
//!
//! Once the vendor has given its word, a person's "none" does not stand in for it when it no longer
//! holds. A person's "possible" goes before it, also when it is given while the account is asked.

use std::{
    cell::RefCell,
    collections::HashMap,
    fs, io,
    path::Path,
    sync::{Arc, Mutex},
};

use super::{
    claude_usage::ProgramFile,
    extra_usage::{Observation, ProgramAnswer, SignInScope},
    sign_in_mark::Mark,
};
use crate::{
    store::{AccountRecord, NewestStop, Store, StoreError},
    supervisor::Service,
    wire::{
        accounts::{
            AccountClient, AccountKind, AccountOverage, CodexTopUp, ExtraChargeSource, LimitSource,
            LimitVerdict, Payer, SignInState,
        },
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
    codex: Option<Arc<CodexStopProof>>,
}

/// The vendor's own word that nothing is charged past the plan, and what it was given for.
struct SaidOff {
    word: Observation,
    row: AccountRecord,
    /// The files of the sign-in and the installed client, unless one of them is newer than the word.
    given_for: Option<(Mark, ProgramFile)>,
}

/// The word just before an agent's own question. Only that request can take it to admission.
#[derive(Default)]
pub(crate) struct CodexStopRead(RefCell<Option<Arc<CodexStopProof>>>);

impl CodexStopRead {
    pub(super) fn keep(&self, proof: Option<CodexStopProof>) {
        *self.0.borrow_mut() = proof.map(Arc::new);
    }

    pub(crate) fn proof(&self, account: &str) -> Option<Arc<CodexStopProof>> {
        self.0
            .borrow()
            .as_ref()
            .filter(|proof| proof.before.account.id == account)
            .cloned()
    }
}

/// Confirmed zero credits and explicit top-up off, scoped to one unanswered stop.
pub(crate) struct CodexStopProof {
    before: AccountRecord,
    word: Observation,
    stop: NewestStop,
    auth: Mark,
    captured_at: i64,
    unanswered_at: Option<i64>,
}

impl CodexStopProof {
    pub(super) fn capture(
        row: &AccountRecord,
        stop: NewestStop,
        at: i64,
        fresh_ms: i64,
    ) -> Option<Self> {
        let word = row.charges.evidence.program?;
        if !codex_without_top_up(row)
            || word.source != ExtraChargeSource::CodexCredits
            || word.answer != ProgramAnswer::ZeroCredits
            || !word.fresh(at, fresh_ms)
        {
            return None;
        }
        let auth = codex_sign_in(row.canonical.as_path());
        auth.unchanged_since(word.at).then(|| Self {
            before: row.clone(),
            word,
            stop,
            auth,
            captured_at: at,
            unanswered_at: None,
        })
    }

    pub(super) fn after_question(mut self, unanswered_at: Option<i64>) -> Option<Self> {
        let asked_at = unanswered_at?;
        if asked_at < self.captured_at || asked_at <= self.stop.since || asked_at <= self.word.at {
            return None;
        }
        self.unanswered_at = Some(asked_at);
        Some(self)
    }

    pub(super) fn is_for(&self, stop: NewestStop) -> bool {
        stop.same_as(self.stop)
    }

    pub(super) fn still_holds(
        &self,
        store: &Store,
        row: &AccountRecord,
        stop: NewestStop,
        at: i64,
        fresh_ms: i64,
    ) -> Result<bool, StoreError> {
        let same_word = row.charges.evidence.program == Some(self.word.without_confirmation());
        let unanswered = row.account.limits.as_ref().is_some_and(|reading| {
            reading.source == LimitSource::CodexAppServer
                && reading.verdict == LimitVerdict::Unknown
                && reading.windows.is_empty()
                && reading.codex_credits.is_none()
        });
        Ok(self.is_for(stop)
            && row.account.id == self.before.account.id
            && self.word.fresh(at, fresh_ms)
            && same_word
            && unanswered
            && codex_without_top_up(row)
            && row.file_id == self.before.file_id
            && row.canonical == self.before.canonical
            && SignInScope::of(&row.account.sign_in)
                .is_some_and(|scope| Some(scope) == SignInScope::of(&self.before.account.sign_in))
            && self.unanswered_at.is_some()
            && store.limits_last_question(&row.account.id)? == self.unanswered_at
            && self.auth.is_still(&codex_sign_in(row.canonical.as_path())))
    }
}

fn codex_without_top_up(row: &AccountRecord) -> bool {
    row.account.client == AccountClient::Codex
        && row.account.kind == AccountKind::Subscription
        && row.account.sign_in.state == SignInState::SignedIn
        && row.account.payer() == Payer::Plan
        && row.charges.codex_top_up == Some(CodexTopUp::Off)
        && !row.charges.contradicted
        && !person_says_possible(row)
}

fn codex_sign_in(home: &Path) -> Mark {
    // File is the default. Keyring, auto and ephemeral do not provide an auth file that
    // proves which account would be used. Never open the auth file.
    let file_backed = match fs::read_to_string(home.join("config.toml")) {
        Ok(config) => toml::from_str::<toml::Table>(&config).is_ok_and(|table| {
            table
                .get("cli_auth_credentials_store")
                .is_none_or(|store| store.as_str() == Some("file"))
        }),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    };
    if file_backed {
        Mark::codex_file(home)
    } else {
        Mark::Unreadable
    }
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
        let mut proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        proofs.insert(
            row.account.id,
            Asked {
                before,
                said_off,
                codex: None,
            },
        );
    }

    pub(super) fn keep_codex_restore_proof(&self, id: &str, proof: CodexStopProof) {
        let mut proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        proofs.insert(
            id.to_owned(),
            Asked {
                before: None,
                said_off: None,
                codex: Some(Arc::new(proof)),
            },
        );
    }

    pub(super) fn codex_restore_proof(&self, id: &str) -> Option<Arc<CodexStopProof>> {
        let proofs = self
            .accounts
            .restore_proofs
            .0
            .lock()
            .expect("proofs poisoned");
        proofs.get(id)?.codex.clone()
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
        if row.account.client != AccountClient::ClaudeCode {
            return None;
        }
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
