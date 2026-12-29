use serde_json::json;

use super::{Error, ErrorCode, Result, Service, get, internal, invalid, now, store_error};
use crate::{
    ipc::error,
    pick::pace::{Mark, signed_out, vendor_reset, weekly_window},
    store::AccountRecord,
    supervisor::timestamp,
    wire::{
        accounts::{AccountClient, AccountKind, PaceSetArgs, PaceSetResult, parse_limit_timestamp},
        common::Principal,
        usage::UsagePaceMode,
    },
};

impl Service {
    pub(crate) fn set_account_pace(
        &self,
        principal: &Principal,
        args: &PaceSetArgs,
    ) -> Result<PaceSetResult> {
        let id = &args.account_id;
        let handle = self.store_handle().ok_or_else(internal)?;
        let initial = {
            let store = handle.lock().expect("store poisoned");
            let row = get(&store, id)?;
            if row.account.kind != AccountKind::Subscription {
                return Err(invalid("/args/account_id", "subscription_required"));
            }
            let marks = store.account_paces();
            if args.pace == UsagePaceMode::Slowed {
                let pass = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
                let changed = marks
                    .set(self.platform.paths.as_ref(), &store, id, None, now())
                    .map_err(store_error)?;
                drop(pass);
                if changed {
                    self.publish_account(row, false);
                }
                return Ok(PaceSetResult {
                    pace: args.pace,
                    until: None,
                });
            }

            self.require_account_home(&row)?;
            if signed_out(&row, now()) {
                return Err(reset_unknown(id, "signed_out"));
            }
            if let Some(end) = marks.until(&row, now()) {
                return Ok(full(end));
            }
            row
        };

        // A normal account refresh may use the already current reading or a live Claude
        // session's own reading. No lock spans a vendor question.
        self.read_account_limits(id)?;
        let store = handle.lock().expect("store poisoned");
        let row = get(&store, id)?;
        self.require_account_home(&row)?;
        if signed_out(&row, now()) {
            return Err(reset_unknown(id, "signed_out"));
        }
        if row.account.kind != AccountKind::Subscription {
            return Err(invalid("/args/account_id", "subscription_required"));
        }
        if row.canonical != initial.canonical
            || !row.file_id.same_object(&initial.file_id)
            || changed_sign_in(&initial, &row)
        {
            return Err(reset_unknown(id, "no_reading"));
        }

        let at = now();
        let marks = store.account_paces();
        if let Some(end) = marks.until(&row, at) {
            return Ok(full(end));
        }
        let reading = row
            .account
            .limits
            .as_ref()
            .ok_or_else(|| reset_unknown(id, "no_reading"))?;
        let sample = parse_limit_timestamp(&reading.read_at)
            .filter(|sample| *sample <= at)
            .ok_or_else(|| reset_unknown(id, "no_reading"))?;
        let live_claude = row.account.client == AccountClient::ClaudeCode
            && store.has_live_claude_account(id).map_err(store_error)?;
        if !live_claude
            && (at.saturating_sub(sample) > self.accounts.limits.fresh_ms
                || row.limit_failure.is_some_and(|(_, when)| when >= sample))
        {
            return Err(reset_unknown(id, "no_reading"));
        }
        let window = weekly_window(row.account.client, reading)
            .ok_or_else(|| reset_unknown(id, "no_weekly_window"))?;
        let end = vendor_reset(reading, window)
            .filter(|end| *end > at)
            .ok_or_else(|| reset_unknown(id, "no_reset"))?;
        let pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        marks
            .set(
                self.platform.paths.as_ref(),
                &store,
                id,
                Some(Mark::new(window, end, at)),
                at,
            )
            .map_err(store_error)?;
        drop(pass);
        self.publish_account(row, false);
        Ok(full(end))
    }
}

fn changed_sign_in(before: &AccountRecord, after: &AccountRecord) -> bool {
    let before = &before.account.sign_in;
    let after = &after.account.sign_in;
    before.identity.is_some() && before.identity != after.identity
        || before.method.is_some() && before.method != after.method
}

fn full(end: i64) -> PaceSetResult {
    PaceSetResult {
        pace: UsagePaceMode::Full,
        until: Some(timestamp(end)),
    }
}

fn reset_unknown(id: &str, why: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::PaceResetUnknown,
        "The account's next weekly reset is unknown",
        true,
        json!({"account_id": id, "why": why}),
    )
}
