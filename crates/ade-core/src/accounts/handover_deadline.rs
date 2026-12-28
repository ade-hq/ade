//! One deadline for the synchronous vendor questions that prepare a handover.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use crate::wire::agents::AccountClient;

#[derive(Clone, Copy)]
struct Budget {
    until: Instant,
    last: Option<AccountClient>,
}

thread_local! {
    static ACTIVE: Cell<Option<Budget>> = const { Cell::new(None) };
}

pub(crate) fn check<T>(until: Instant, read: impl FnOnce() -> T) -> Result<T, AccountClient> {
    struct Reset(Option<Budget>);
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.set(self.0);
        }
    }

    let initial = Budget { until, last: None };
    let _reset = Reset(ACTIVE.replace(Some(initial)));
    let answer = read();
    if let Some(budget) = ACTIVE.get()
        && Instant::now() >= budget.until
        && let Some(client) = budget.last
    {
        return Err(client);
    }
    Ok(answer)
}

/// Keep the program that used up the budget if later candidates have no time left to run.
pub(crate) fn limit(client: AccountClient, local: Instant) -> Instant {
    let Some(mut budget) = ACTIVE.get() else {
        return local;
    };
    if Instant::now() < budget.until || budget.last.is_none() {
        budget.last = Some(client);
        ACTIVE.set(Some(budget));
    }
    local.min(budget.until)
}

pub(crate) fn duration(client: AccountClient, local: Duration) -> Duration {
    remaining(client).map_or(local, |remaining| local.min(remaining))
}

pub(crate) fn remaining(client: AccountClient) -> Option<Duration> {
    let budget = ACTIVE.get()?;
    let until = limit(client, budget.until);
    Some(until.saturating_duration_since(Instant::now()))
}
