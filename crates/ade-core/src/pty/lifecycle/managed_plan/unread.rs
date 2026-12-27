//! An agent that waits for an account whose kept reserve is over and whose limits nobody knows since
//! (accounts.md 5.3). The core looks every quarter of an hour for an hour, and then says once that it
//! does not start the agent by itself.

use super::*;
use crate::supervisor::{duty::DATED_RECHECK_MS, timestamp};

/// The last look comes at its end.
const HOUR_MS: i64 = 4 * DATED_RECHECK_MS;

/// How long a try can take. The next time is written before the try, so that a core which stops
/// within it does not lose the wait.
const TRY_MS: i64 = 300_000;

pub(super) const DETAIL: &str = "The limits of the account that could take this agent are unknown";

fn since(skip: &AccountMoveSkip) -> Option<i64> {
    skip.unread_since.as_deref().and_then(parse_limit_timestamp)
}

/// Whether the core has looked at this account for the last time.
pub(super) fn over(skip: &AccountMoveSkip) -> bool {
    skip.unread_since.is_some() && skip.until.is_none()
}

/// Gives each account that this try found without a reading its next time, counted from the first
/// such look, also where the try was for another one. Whether the hour is over for one of them and
/// nobody has been told. `end_told`: nothing had a time before this try, so whoever waits has been.
pub(in crate::pty::lifecycle) fn count(
    store: &Store,
    terminal: &str,
    end_told: bool,
    skipped: &mut [AccountMoveSkip],
) -> Result<bool> {
    let standing = store.active_move_block(terminal).map_err(store_failure)?;
    let at = now();
    let mut ends = false;
    for skip in skipped {
        let unread = skip.reason == MoveSkipReason::ReadingUnknown
            && skip.unanswered.is_none()
            && skip.client_version.is_none();
        let known = (standing.iter().flat_map(|block| &block.skipped))
            .find(|known| known.account_id == skip.account_id && known.unread_since.is_some());
        // An account whose time nobody ever knew gets none here either.
        if !unread || (skip.until.is_none() && known.is_none()) {
            continue;
        }
        // The clock can have been set back since.
        let first = (known.and_then(since)).map_or(at, |first| first.min(at));
        let next = if known.is_some_and(over) {
            ends |= !end_told;
            None
        } else {
            let next = (1..=HOUR_MS / DATED_RECHECK_MS)
                .map(|look| first.saturating_add(look * DATED_RECHECK_MS))
                .find(|next| *next > at);
            ends |= next.is_none();
            next
        };
        skip.until = next.map(timestamp);
        skip.unread_since = Some(timestamp(first));
    }
    Ok(ends)
}

/// Looks at the times of a block and writes the next ones into it. The accounts that a try is due
/// for, and whether the last try of one was cut short, so that only its end is still to be told.
pub(super) fn due(
    store: &Store,
    block: &mut AccountMoveBlocked,
    at: i64,
) -> Result<(BTreeSet<String>, bool)> {
    let mut tries = BTreeSet::new();
    let mut ends = false;
    let shown = store
        .shown_move_block(block.clone())
        .map_err(store_failure)?;
    for (skip, shown) in block.skipped.iter_mut().zip(shown.skipped) {
        let until = skip.until.as_deref().and_then(parse_limit_timestamp);
        let (Some(first), Some(until)) = (since(skip), until) else {
            continue;
        };
        let end = first.saturating_add(HOUR_MS);
        // No time is further away: this one was written by a clock that has been set back.
        if until > at && until <= at.saturating_add(HOUR_MS) {
            continue;
        }
        if shown.until.is_none() {
            // The project would not move the agent there, so nobody waits for this account.
            skip.until = None;
            skip.unread_since = None;
        } else if until <= at && until > end {
            // Only the last try writes a time after the hour.
            skip.until = None;
            ends = true;
            continue;
        } else {
            let next = at.saturating_add(TRY_MS);
            // A try that comes late but within the hour is not the last one, also if it is cut.
            let next = if at < end { next.min(end) } else { next };
            skip.until = Some(timestamp(next));
        }
        tries.insert(skip.account_id.clone());
    }
    Ok((tries, ends))
}

/// The agent is not the core's to start: a person has stopped it, its recovery looks by itself, or
/// it works at its prompt again.
pub(super) fn give_up(service: &Service, store: &mut Store, row: &TerminalRecord) -> Result<()> {
    let standing = store.active_move_block(&row.id).map_err(store_failure)?;
    let Some(mut block) = standing.filter(|block| {
        (block.skipped.iter()).any(|skip| skip.unread_since.is_some() && skip.until.is_some())
    }) else {
        return Ok(());
    };
    for skip in &mut block.skipped {
        if skip.unread_since.take().is_some() {
            skip.until = None;
        }
    }
    store
        .update_move_block_skips(&block)
        .map_err(store_failure)?;
    let row = super::super::terminal(store, &row.id)?;
    service.pty.publish_updated(service, store, row)
}
