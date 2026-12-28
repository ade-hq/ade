//! Owner consent for an account's rolling spend limit.

use super::{Result, get, invalid, progress, store_error};
use crate::{
    ipc::{Receipt, control::grants, internal, object},
    store::{Change, Completion, OperationTarget, Store, spending::period_start},
    supervisor::{Service, now},
    wire::{
        JsonObject,
        account_keys::AccountKeyState,
        accounts::{
            Account, AccountClient, AccountKind, AccountResult, AccountSpending,
            AccountSpendingSetArgs,
        },
        common::{Principal, PrincipalKind},
    },
};

const MAX_AMOUNT: u64 = 9_007_199_254_740_991;

impl Service {
    pub(crate) fn set_account_spending(
        &self,
        store: &mut Store,
        receipt: &Receipt,
        principal: &Principal,
        args: &AccountSpendingSetArgs,
    ) -> Result<JsonObject> {
        if !matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
            return Err(grants::denied(
                principal.set,
                "account.spending_set",
                "owner_only",
            ));
        }
        let mut request = receipt.request.clone();
        request.target = Some(OperationTarget {
            kind: "account".into(),
            id: args.account_id.clone(),
        });
        let receipt = Receipt { request };
        if let Some(replayed) = receipt.check(store)? {
            return Ok(replayed);
        }

        let mut row = get(store, &args.account_id)?;
        if !matches!(
            row.account.client,
            AccountClient::ClaudeCode | AccountClient::Codex
        ) || !matches!(row.account.kind, AccountKind::ApiKey | AccountKind::Prepaid)
        {
            return Err(invalid("/args/account_id", "not_a_paid_account"));
        }
        let limit = &args.limit;
        if limit.currency != "USD" {
            return Err(invalid("/args/limit/currency", "usd_required"));
        }
        if !(1..=MAX_AMOUNT).contains(&limit.amount_minor) {
            return Err(invalid(
                "/args/limit/amount_minor",
                "invalid_spending_amount",
            ));
        }
        if args
            .task_limit_minor
            .is_some_and(|amount| !(1..=limit.amount_minor).contains(&amount))
        {
            return Err(invalid("/args/task_limit_minor", "invalid_spending_amount"));
        }
        let current = row.account.spending.as_ref();
        let revision = current.map_or(0, |terms| terms.revision);
        if revision != args.expected_revision {
            return Err(invalid("/args/expected_revision", "stale_revision"));
        }
        let key = row.account.key.as_ref();
        if args.on
            && key.is_some_and(|key| key.state != AccountKeyState::Stored || key.slot.is_none())
        {
            return Err(invalid("/args/account_id", "key_not_available"));
        }
        let key_slot = key.and_then(|key| key.slot);
        let already_on = current.is_some_and(|terms| terms.on)
            && store
                .spending_slot_matches(&args.account_id, key_slot)
                .map_err(store_error)?;
        let enabling = args.on && !already_on;
        let raising = current.is_some_and(|terms| raises_limit(terms, args));
        let needs_consent = enabling || raising;
        if needs_consent && !args.confirm_spend {
            return Err(invalid("/args/confirm_spend", "spending_consent_required"));
        }
        let at = now();
        let mut terms = AccountSpending {
            revision: revision.checked_add(1).ok_or_else(internal)?,
            on: args.on,
            restored: !args.on && current.is_some_and(|terms| terms.restored),
            replaced: !args.on && current.is_some_and(|terms| terms.replaced),
            limit: Some(limit.clone()),
            task_limit_minor: args.task_limit_minor,
            spent: None,
            held: None,
        };
        store
            .include_spending_totals(&args.account_id, &mut terms, at)
            .map_err(store_error)?;
        row.account.spending = Some(terms.clone());
        let account = self.account_view(row);
        let result = object(AccountResult {
            account: account.clone(),
        });
        let actor = principal.device_id.as_deref().unwrap_or("owner");
        if let Some(replayed) = receipt.admit_completed(
            store,
            &progress(),
            &[Change::PutAccountSpending {
                account_id: &args.account_id,
                terms: &terms,
                key_slot,
                consent: needs_consent.then_some((actor, at)),
            }],
            &Completion::Succeeded(result.clone()),
        )? {
            return Ok(replayed);
        }
        self.publish_account_receipt(store, &receipt);
        self.publish_account_snapshot(account, false);
        Ok(result)
    }
}

/// Update the view used by the key receipt. The caller writes these same terms
/// after selecting the new key-store entry, in the receipt's transaction.
pub(super) fn suspend_after_key_change(
    account: &mut Account,
    replacement: bool,
) -> Option<AccountSpending> {
    let mut terms = match account.spending.clone() {
        Some(saved) => saved,
        None if replacement => AccountSpending {
            revision: 0,
            on: false,
            restored: false,
            replaced: false,
            limit: None,
            task_limit_minor: None,
            spent: None,
            held: None,
        },
        None => return None,
    };
    // SQLite stores a signed 64-bit revision. Adding one here cannot wrap u64.
    terms.revision += 1;
    terms.on = false;
    terms.replaced |= replacement;
    account.spending = Some(terms.clone());
    Some(terms)
}

fn raises_limit(previous: &AccountSpending, args: &AccountSpendingSetArgs) -> bool {
    previous.limit.as_ref().is_some_and(|cap| {
        args.limit.amount_minor > cap.amount_minor
            || period_start(&args.limit.period, 0) > period_start(&cap.period, 0)
            || args.task_limit_minor.unwrap_or(u64::MAX)
                > previous.task_limit_minor.unwrap_or(u64::MAX)
    })
}
