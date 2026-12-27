use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{Environment, SecretValue};

use crate::{
    accounts::billing_route::require_owned_key_route,
    store::{AccountRecord, Store},
    supervisor::Service,
    wire::{accounts::AccountClient, events::SubscriptionData, terminals::KeyRouteRefusal},
};

use super::{Failure, Result, Session};

/// The settings inputs checked at launch, held only for this generation.
pub(super) struct Route {
    client: AccountClient,
    account: String,
    home: PathBuf,
    cwd: PathBuf,
    env: Environment,
}

#[derive(Default)]
pub(super) struct Refusals {
    generation: Option<u64>,
    shown: Option<KeyRouteRefusal>,
    notified: HashSet<KeyRouteRefusal>,
}

impl Refusals {
    fn record(&mut self, generation: u64, refusal: Option<KeyRouteRefusal>) -> (bool, bool) {
        if self.generation != Some(generation) {
            *self = Self {
                generation: Some(generation),
                ..Self::default()
            };
        }
        if self.shown == refusal {
            return (false, false);
        }
        let notify = refusal
            .as_ref()
            .is_some_and(|reason| self.notified.insert(reason.clone()));
        self.shown = refusal;
        (true, notify)
    }
}

impl Route {
    pub(super) fn checked(
        service: &Service,
        client: AccountClient,
        account: &str,
        home: &Path,
        cwd: &Path,
        env: &Environment,
    ) -> Result<Self> {
        require_owned_key_route(service, client, account, home, cwd, env)?;
        Ok(Self {
            client,
            account: account.into(),
            home: home.into(),
            cwd: cwd.into(),
            env: env.clone(),
        })
    }

    pub(super) fn is_for(&self, row: &AccountRecord) -> bool {
        row.account.id == self.account && row.account.client == self.client
    }

    pub(super) fn hand_out(
        &self,
        service: &Service,
        read: impl FnOnce() -> Option<SecretValue>,
    ) -> Result<Option<SecretValue>> {
        let check = || {
            require_owned_key_route(
                service,
                self.client,
                &self.account,
                &self.home,
                &self.cwd,
                &self.env,
            )
        };
        check()?;
        let key = read();
        // The store may take time to answer. Discard a key if the files changed in that interval.
        if key.is_some() {
            check()?;
        }
        Ok(key)
    }
}

impl Session {
    pub(super) fn key_route_refusal(&self, generation: u64) -> Option<KeyRouteRefusal> {
        let refusals = self.key_route_refusals.lock().expect("key route poisoned");
        if refusals.generation != Some(generation) {
            return None;
        }
        refusals.shown.clone()
    }

    pub(super) fn publish_key_route_refusal(
        &self,
        service: &Arc<Service>,
        store: &Mutex<Store>,
        generation: u64,
        refusal: Option<KeyRouteRefusal>,
    ) {
        let (changed, notify) = self
            .key_route_refusals
            .lock()
            .expect("key route poisoned")
            .record(generation, refusal.clone());
        if !changed {
            return;
        }
        let (project_id, project, title) = {
            let store = store.lock().expect("store poisoned");
            let Ok(Some(row)) = store.terminal(&self.id) else {
                return;
            };
            let project_id = row.project_id.clone();
            let project = project_id
                .as_deref()
                .and_then(|id| store.project(id).ok().flatten())
                .map(|project| project.name);
            let Ok(view) = service.pty.load_view(service, &store, row) else {
                return;
            };
            let title = view.title.clone();
            service.hub.publish(
                SubscriptionData::TerminalUpdated { terminal: view },
                project_id.clone(),
            );
            (project_id, project, title)
        };
        if notify && let Some(refusal) = refusal {
            service.notifications.key_route_refused(
                service,
                &refusal,
                (project.as_deref(), &title),
                (&self.id, project_id.as_deref()),
            );
        }
    }
}

pub(super) fn named_refusal(refusal: &Failure) -> Option<KeyRouteRefusal> {
    let field = |name: &str| {
        refusal
            .details
            .get(name)
            .and_then(serde_json::Value::as_str)
    };
    Some(KeyRouteRefusal {
        path: field("path")?.to_owned(),
        vendor: field("vendor")?.to_owned(),
        host: field("host").map(str::to_owned),
    })
}

#[cfg(test)]
mod tests;
