use super::*;
use crate::store::gate_continuations::GateContinuationStop;

/// The current plan and the stopped generation must still call for a gate move. All callers
/// reusing a startup claim check this under the same store guard as their admission or launch.
pub(super) fn still_eligible(
    service: &Service,
    store: &Store,
    terminal: &str,
    generation: u64,
) -> Result<bool> {
    if service.pty.check_stopping().is_err()
        || service.window_close_pending()
        || !store
            .gate_continuation_claimed(terminal, generation)
            .map_err(store_failure)?
    {
        return Ok(false);
    }
    let Some((role, stop)) = store
        .gate_continuation_source(terminal, generation)
        .map_err(store_failure)?
    else {
        return Ok(false);
    };
    if managed_plan::paused(service, store, &role.project_id)? {
        return Ok(false);
    }
    if matches!(stop, GateContinuationStop::RemovedFromPlan) {
        return Ok(true);
    }
    let Some(account) = store
        .claude_account(terminal, generation)
        .map_err(store_failure)?
    else {
        return Ok(false);
    };
    managed_plan::source_blocked(
        service,
        store,
        (&role.project_id, &role.id),
        &account.account_id,
        (terminal, generation),
    )
}
