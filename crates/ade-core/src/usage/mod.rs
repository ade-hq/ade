//! The usage feature (usage.md): `usage.limits`, `usage.spend`, `usage.models` and
//! `usage.changed`.

use std::sync::{Arc, Weak};

use serde_json::json;

use crate::{
    ipc::{error, internal, not_found, object},
    pick,
    store::{Store, StoreError, UsageCommit},
    supervisor::{Service, now},
    wire::{
        JsonObject,
        accounts::AccountClient,
        common::{Error, ErrorCode},
        events::SubscriptionData,
        usage::{
            UsageLimitsArgs, UsageLimitsResult, UsageModelsArgs, UsagePeriod, UsageSpendArgs,
            UsageSpendResult,
        },
    },
};

mod api_grants;
pub(crate) mod events;
#[cfg(test)]
pub(crate) mod fixture;
pub(crate) mod forecast;
pub(crate) mod holds;
mod limits;
mod outcomes;
mod pace;
pub(crate) mod rates;
mod spend;
pub(crate) mod visible;

/// A read of the views that failed.
#[derive(Debug)]
pub(crate) enum Fail {
    Store,
    NotFound(&'static str, String),
    InvalidPeriod(&'static str),
}

impl From<StoreError> for Fail {
    fn from(_: StoreError) -> Self {
        Self::Store
    }
}

impl Fail {
    fn into_error(self) -> Error<ErrorCode> {
        match self {
            Self::Store => internal(),
            Self::NotFound(kind, id) => not_found(kind, id),
            Self::InvalidPeriod(message) => error(
                ErrorCode::InvalidArgument,
                message,
                false,
                json!({"pointer": "/args/period"}),
            ),
        }
    }
}

/// The order of clients in every list of the views (usage.md 2.4).
pub(crate) fn client_rank(client: AccountClient) -> u8 {
    match client {
        AccountClient::ClaudeCode => 0,
        AccountClient::Codex => 1,
        AccountClient::QwenCode => 2,
        AccountClient::Antigravity => 3,
        AccountClient::OpenCode2 => 4,
    }
}

/// What the core keeps for the usage views.
pub(crate) struct Usage {
    pub(crate) rates: rates::RateTable,
    /// The shipped rate file failed its check: nothing is priced (usage.md 5.11).
    pub(crate) rates_invalid: bool,
    pub(crate) events: Arc<events::Coalescer>,
    pub(crate) visible: visible::VisibleLimits,
}

impl Usage {
    pub(crate) fn load() -> Self {
        let (rates, rates_invalid) = rates::RateTable::shipped();
        Self {
            rates,
            rates_invalid,
            events: Arc::default(),
            visible: visible::VisibleLimits::default(),
        }
    }
}

impl Service {
    pub(crate) fn usage_limits(
        &self,
        args: &UsageLimitsArgs,
    ) -> Result<UsageLimitsResult, Error<ErrorCode>> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        let as_of = now();
        let fresh_ms = self.accounts.limits.fresh_ms;
        let config = &self.platform.paths.dirs().config;
        let mut result = store
            .read_snapshot(|store: &Store| {
                let mut result = limits::compute(
                    store,
                    args.project_id.as_deref(),
                    as_of,
                    fresh_ms,
                    Some(&self.accounts.limits.qwen_console),
                )?;
                // Nothing is picked by an invalid policy, so there is no pace to show either.
                if let Ok(policy) = pick::load(config, store) {
                    let rules = pick::ForNewWorkers {
                        policy: &policy,
                        room: self.accounts.limits.room_percent,
                        at: as_of,
                    };
                    pace::add(store, &rules, &mut result)?;
                }
                Ok::<_, Fail>(result)
            })
            .map_err(Fail::into_error)?;
        let rows = store.accounts().map_err(|_| internal())?;
        drop(store);
        for account in &mut result.accounts {
            account.home = (rows.iter())
                .find(|row| row.account.id == account.account_id)
                .and_then(|row| self.home_refusal(row));
        }
        self.usage.visible.project(&mut result, &rows, as_of);
        let metered = result
            .accounts
            .iter_mut()
            .filter(|account| api_grants::applies(account.kind));
        let mut api_grants = api_grants::read(config, as_of);
        for account in metered {
            account.api_grant = api_grants.remove(&account.account_id);
        }
        Ok(result)
    }

    pub(crate) fn usage_spend(
        &self,
        args: &UsageSpendArgs,
    ) -> Result<UsageSpendResult, Error<ErrorCode>> {
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        let as_of = now();
        store
            .read_snapshot(|store: &Store| spend::spend(store, &self.usage.rates, args, as_of))
            .map_err(Fail::into_error)
    }

    pub(crate) fn usage_models(
        &self,
        args: &UsageModelsArgs,
        tasks: bool,
    ) -> Result<JsonObject, Error<ErrorCode>> {
        if matches!(args.period, UsagePeriod::Calendar(_)) {
            return Err(Fail::InvalidPeriod("Model usage requires a rolling period").into_error());
        }
        let handle = self.store_handle().ok_or_else(internal)?;
        let store = handle.lock().expect("store poisoned");
        let as_of = now();
        store
            .read_snapshot(|store: &Store| {
                let result = spend::models(store, &self.usage.rates, args, as_of)?;
                if tasks {
                    outcomes::add_outcomes(store, args, as_of, result).map(object)
                } else {
                    Ok(object(result))
                }
            })
            .map_err(Fail::into_error)
    }

    /// The sink the store calls after it commits usage buckets (usage.md 5.6).
    pub(crate) fn usage_sink(self: &Arc<Self>) -> crate::store::UsageSink {
        let service: Weak<Service> = Arc::downgrade(self);
        Arc::new(move |commit| {
            if let Some(service) = service.upgrade() {
                service.usage_committed(&commit);
            }
        })
    }

    fn usage_committed(self: &Arc<Self>, commit: &UsageCommit) {
        if self.usage_commit_at(commit, &now) {
            self.ensure_usage_flusher();
        }
    }

    /// Decide and publish a commit's events under the delivery order, reading the clock once the
    /// order is held. True when something is held for a later slot.
    pub(crate) fn usage_commit_at(&self, commit: &UsageCommit, clock: &dyn Fn() -> i64) -> bool {
        let _order = self.usage.events.ordered();
        let outcome = self.usage.events.commit(commit, clock());
        if let Some(data) = outcome.publish {
            self.hub.publish(SubscriptionData::UsageChanged(data), None);
        }
        outcome.held
    }

    /// Publish the held events whose slots have come, in the delivery order.
    pub(crate) fn usage_flush_at(&self, clock: &dyn Fn() -> i64) -> bool {
        let _order = self.usage.events.ordered();
        let due = self.usage.events.take_due(clock());
        let any = !due.is_empty();
        for data in due {
            self.hub.publish(SubscriptionData::UsageChanged(data), None);
        }
        any
    }

    /// Run the thread that publishes held events when their slots come.
    fn ensure_usage_flusher(self: &Arc<Self>) {
        let events = self.usage.events.clone();
        if !events.claim_flusher() {
            return;
        }
        let service = Arc::downgrade(self);
        let worker = events.clone();
        let spawned = std::thread::Builder::new()
            .name("ade-usage-events".into())
            .spawn(move || {
                while worker.wait(now).is_some() {
                    let Some(service) = service.upgrade() else {
                        break;
                    };
                    service.usage_flush_at(&now);
                }
            });
        if spawned.is_err() {
            events.release_flusher_after_failure();
            self.trace("usage.events_flusher_failed");
        }
    }
}
