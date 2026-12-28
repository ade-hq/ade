//! The vendor's read-only model list. Refresh runs separately from selection and launch.

use std::{
    collections::{HashMap, HashSet},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

use serde_json::Value;

use super::{
    AccountBinding, Catalogue, MAX_MODELS, MIN_ATTEMPT, STALE_MS, Snapshot, Source, Why, label,
    model_id,
};
use crate::{
    accounts::{agy_usage, vendor_output, versions},
    agents,
    store::AccountRecord,
    supervisor::{Service, now},
    wire::accounts::{AccountClient, AccountModelOption},
};

const OUTPUT_BYTES: u64 = 256 * 1024;

#[derive(Default)]
pub(super) struct Lists {
    entries: Mutex<HashMap<String, Entry>>,
    settled: Condvar,
}

struct Entry {
    account: AccountBinding,
    snapshot: Option<Snapshot>,
    error: Option<Why>,
    attempt: Instant,
    reading: bool,
}

impl Lists {
    pub(super) fn remove(&self, id: &str) {
        self.entries
            .lock()
            .expect("Antigravity model lists poisoned")
            .remove(id);
        self.settled.notify_all();
    }

    pub(super) fn remove_binding(&self, row: &AccountRecord) {
        let mut lists = self
            .entries
            .lock()
            .expect("Antigravity model lists poisoned");
        let id = &row.account.id;
        if lists.get(id).is_some_and(|entry| {
            entry.account.path == row.canonical && entry.account.home == row.file_id
        }) {
            lists.remove(id);
            self.settled.notify_all();
        }
    }

    pub(super) fn cached(&self, row: &AccountRecord) -> Catalogue {
        let lists = self
            .entries
            .lock()
            .expect("Antigravity model lists poisoned");
        let entry = lists
            .get(&row.account.id)
            .filter(|entry| entry.account == AccountBinding::from(row));
        Catalogue {
            snapshot: entry.and_then(|entry| entry.snapshot.clone()),
            error: entry.and_then(|entry| entry.error),
            refreshable: true,
            ..Catalogue::default()
        }
    }

    pub(super) fn begin(&self, row: &AccountRecord, force: bool) -> Option<Instant> {
        let mut lists = self
            .entries
            .lock()
            .expect("Antigravity model lists poisoned");
        let id = &row.account.id;
        let account = AccountBinding::from(row);
        let attempt = Instant::now();
        if let Some(entry) = lists.get_mut(id).filter(|entry| entry.account == account) {
            let fresh = entry.error.is_none()
                && entry
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.fetched_at)
                    .is_some_and(|at| now() < at + STALE_MS);
            if entry.reading
                || attempt.duration_since(entry.attempt) < MIN_ATTEMPT
                || !force && fresh
            {
                return None;
            }
            entry.attempt = attempt;
            entry.reading = true;
        } else {
            lists.insert(
                id.clone(),
                Entry {
                    account,
                    snapshot: None,
                    error: None,
                    attempt,
                    reading: true,
                },
            );
        }
        Some(attempt)
    }

    pub(super) fn wait(&self, row: &AccountRecord, until: Instant) {
        let binding = AccountBinding::from(row);
        let entries = self
            .entries
            .lock()
            .expect("Antigravity model lists poisoned");
        drop(
            self.settled
                .wait_timeout_while(
                    entries,
                    until.saturating_duration_since(Instant::now()),
                    |entries| {
                        entries
                            .get(&row.account.id)
                            .is_some_and(|entry| entry.account == binding && entry.reading)
                    },
                )
                .expect("Antigravity model lists poisoned"),
        );
    }

    pub(super) fn finish(
        &self,
        row: &AccountRecord,
        attempt: Instant,
        result: Result<Snapshot, Why>,
    ) {
        let mut lists = self
            .entries
            .lock()
            .expect("Antigravity model lists poisoned");
        let Some(entry) = lists
            .get_mut(&row.account.id)
            .filter(|entry| entry.attempt == attempt && entry.account == AccountBinding::from(row))
        else {
            return;
        };
        entry.reading = false;
        self.settled.notify_all();
        match result {
            Ok(snapshot) => {
                entry.snapshot = Some(snapshot);
                entry.error = None;
            }
            Err(why) => {
                entry.error = Some(why);
                if matches!(why, Why::AuthRequired | Why::AccessDenied) {
                    entry.snapshot = None;
                }
            }
        }
    }
}

pub(super) fn read(service: &Service, row: &AccountRecord) -> Result<Snapshot, Why> {
    read_until(
        service,
        row,
        Instant::now() + service.accounts.vendor_timeout,
    )
}

pub(super) fn read_until(
    service: &Service,
    row: &AccountRecord,
    until: Instant,
) -> Result<Snapshot, Why> {
    let until = crate::accounts::handover_deadline::limit(AccountClient::Antigravity, until);
    let platform = &service.platform;
    let (env, program) = agy_usage::command_environment(platform, row).ok_or(Why::Unsupported)?;
    let version = versions::verified_program(
        service,
        AccountClient::Antigravity,
        program.clone(),
        &env,
        remaining(until)?,
    )
    .ok_or(Why::SourceFailed)?;
    if !agents::antigravity::supported(Some(version.trim_start_matches('v'))) {
        return Err(Why::Unsupported);
    }
    let launch = agy_usage::launch_spec(
        platform,
        env,
        program,
        ["--output-format", "json", "models"],
        "agy_models",
    )
    .ok_or(Why::SourceFailed)?;
    let (code, bytes) = vendor_output(platform, &launch, remaining(until)?, OUTPUT_BYTES)
        .ok_or(Why::SourceFailed)?;
    models(code, &bytes).map(|rows| Snapshot {
        rows,
        source: Source::VendorClient,
        fetched_at: Some(now()),
    })
}

fn remaining(until: Instant) -> Result<Duration, Why> {
    until
        .checked_duration_since(Instant::now())
        .ok_or(Why::Timeout)
}

fn models(code: u32, bytes: &[u8]) -> Result<Vec<AccountModelOption>, Why> {
    let output: Value = serde_json::from_slice(bytes).map_err(|_| Why::InvalidCatalog)?;
    if output["status"] == "ERROR" && output["error"] == "authentication required" {
        return Err(Why::AuthRequired);
    }
    if code != 0
        || output["status"] != "SUCCESS"
        || output["num_turns"].as_u64() != Some(0)
        || output
            .get("usage")
            .is_some_and(|usage| usage["total_tokens"].as_u64() != Some(0))
        || output["command"]["name"] != "models"
    {
        return Err(Why::InvalidCatalog);
    }
    let rows = output["command"]["data"]["models"]
        .as_array()
        .filter(|rows| !rows.is_empty() && rows.len() <= MAX_MODELS)
        .ok_or(Why::InvalidCatalog)?;
    let mut seen = HashSet::new();
    let mut models = Vec::with_capacity(rows.len());
    for row in rows {
        let id = row["id"]
            .as_str()
            .and_then(model_id)
            .ok_or(Why::InvalidCatalog)?;
        if !seen.insert(id.clone()) {
            return Err(Why::InvalidCatalog);
        }
        models.push(AccountModelOption {
            id,
            display_name: label(&row["label"]),
            resolved_id: None,
            output_micros_per_mtok: None,
            // Antigravity includes effort in the vendor's model ID.
            efforts: Some(Vec::new()),
        });
    }
    Ok(models)
}
