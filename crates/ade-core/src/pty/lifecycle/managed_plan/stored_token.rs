//! A start by an agent, of another one or of a new session, that nothing but a stored token refuses
//! (accounts.md 3.4).
//!
//! The person can have signed in with their plan again since, outside adehq, and the stored word is
//! then an old one. The refusal is the reason to ask the client once more. It names the plan: the
//! start goes on. Anything else leaves the refusal as it is.

use super::*;
use crate::accounts::sign_in_mark::Mark;

const UNVERIFIED: &str = "billing_unverified";

/// An account whose client named the plan for this start, and the sign-in that it spoke of. Nothing
/// of it is stored, and no other start goes by it.
#[derive(Clone)]
pub(super) struct NamedPlan {
    account: String,
    mark: Mark,
    folder: ade_platform::FileId,
}

impl NamedPlan {
    pub(super) fn is_on(&self, account: &str) -> bool {
        self.account == account
    }

    /// Whether the sign-in in the folder is still the one that the client was asked about.
    pub(super) fn still_stands(&self, service: &Service, store: &Store) -> Result<()> {
        let row = store
            .account(&self.account)
            .map_err(store_failure)?
            .ok_or_else(changed)?;
        if self.folder == row.file_id && self.mark.allows_start(&service.sign_in_mark(&row)) {
            Ok(())
        } else {
            Err(billing_unverified(&self.account))
        }
    }
}

/// The one question of such a start, however many of the plan's accounts stand so.
#[derive(Default)]
pub(in crate::pty::lifecycle) struct TokenQuestion {
    /// The start has no time left for it.
    late: bool,
    asked: bool,
    open: Option<AccountRecord>,
    named: Option<NamedPlan>,
}

impl TokenQuestion {
    pub(in crate::pty::lifecycle) fn within(&mut self, walk: &Walk) {
        self.late = walk.spent();
    }

    pub(super) fn named(&self) -> Option<NamedPlan> {
        self.named.clone()
    }

    /// Whether the refusal leaves an account to ask.
    pub(in crate::pty::lifecycle) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Looks for that account in the decision that refused the start.
    pub(super) fn opens(
        &mut self,
        store: &Store,
        criteria: &Criteria,
        asker: &Asker,
        refused: &Decision,
    ) -> Result<bool> {
        if !self.asked && !self.late && matches!(asker, Asker::Agent(_)) {
            self.open = criteria.stored_token(store, refused)?;
        }
        Ok(self.is_open())
    }

    /// Asks the client who pays. Called with no store lock held.
    pub(in crate::pty::lifecycle) fn ask(&mut self, service: &Service, cwd: &Path) -> Result<()> {
        let Some(row) = self.open.take() else {
            return Ok(());
        };
        self.asked = true;
        let env = billing_environment(service, row.account.client)?;
        let billing = BillingCheck {
            env: &env,
            codex_openai_thread: false,
        };
        let before = crate::accounts::recovery_payer::scoped().then(|| service.sign_in_mark(&row));
        if service.check_payer(&row, cwd, billing).is_ok() {
            let mark = before.or_else(|| service.accounts.proofs.plan_mark(&row));
            self.named = mark.map(|mark| NamedPlan {
                account: row.account.id,
                mark,
                folder: row.file_id,
            });
        }
        Ok(())
    }
}

impl Criteria {
    /// The first account in the plan's order that only its stored token keeps out. Numbers that
    /// nobody has read keep none out here: adehq does not read them while a token is stored, and the
    /// question brings new ones.
    fn stored_token(&self, store: &Store, refused: &Decision) -> Result<Option<AccountRecord>> {
        for (id, _) in gate::managed::entries(&self.plan.plan) {
            let only_token = refused.candidates.iter().any(|row| {
                let mut reasons = row.blockers.iter().map(|blocker| blocker.reason);
                row.account_id.as_deref() == Some(id)
                    && reasons.clone().any(|reason| reason == UNVERIFIED)
                    && reasons.all(|reason| reason == UNVERIFIED || unread_gate(reason))
            });
            if only_token
                && let Some(row) = store.account(id).map_err(store_failure)?
                && self.is_stored_token(&row)
            {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// A stored token without extra charges, where no settings name a token or another payer.
    fn is_stored_token(&self, row: &AccountRecord) -> bool {
        row.account.client == AccountClient::ClaudeCode
            && row.account.payer() == Payer::Token
            && !row.account.is_metered()
            && self.inputs.billing_verified.contains(&row.account.id)
    }

    /// Lets the plan pay where the client has just named it.
    pub(super) fn admit_named_plan(&self, store: &Store, snapshot: &mut Snapshot) -> Result<()> {
        let Some(named) = &self.named_plan else {
            return Ok(());
        };
        let Some(row) = store.account(&named.account).map_err(store_failure)? else {
            return Ok(());
        };
        if self.is_stored_token(&row)
            && let Some(account) = (snapshot.accounts.iter_mut()).find(|one| named.is_on(&one.id))
            && account.unavailable == Some(UNVERIFIED)
        {
            account.unavailable = None;
        }
        Ok(())
    }
}
