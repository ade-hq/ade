//! Recorded API grant observations from ADE's local configuration.

use std::{collections::HashMap, io::Read, path::Path};

use serde_json::Value;

use crate::{
    supervisor::timestamp,
    wire::{
        accounts::{AccountKind, parse_limit_timestamp},
        usage::ApiGrantObservation,
    },
};

const MAX_BYTES: u64 = 256 * 1024;

#[cfg(test)]
#[path = "api_grant_tests.rs"]
mod tests;

pub(super) fn read(config: &Path, as_of: i64) -> HashMap<String, ApiGrantObservation> {
    let Some(records) = read_file(config) else {
        return HashMap::new();
    };
    records
        .into_iter()
        .filter_map(|(account, record)| Some((account, observation(&record, as_of)?)))
        .collect()
}

pub(super) fn applies(kind: AccountKind) -> bool {
    matches!(kind, AccountKind::ApiKey | AccountKind::Prepaid)
}

fn read_file(config: &Path) -> Option<HashMap<String, Value>> {
    let file = ade_platform::open_regular_nofollow(&config.join("api-grants.json")).ok()?;
    let mut bytes = Vec::new();
    if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()? as u64 > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn observation(record: &Value, as_of: i64) -> Option<ApiGrantObservation> {
    let observed_at = parse_limit_timestamp(record["observed_at"].as_str()?)?;
    if observed_at > as_of {
        return None;
    }
    let expires_at = record["expires_at"]
        .as_str()
        .and_then(parse_limit_timestamp)
        .map(timestamp)
        .filter(|expiry| expiry.len() == 24);
    let amount = |field: &str| {
        record[field]
            .as_number()
            .filter(|number| number.as_f64().is_some_and(|number| number >= 0.0))
            .cloned()
    };
    let remaining_usd = amount("remaining_usd");
    let spent_usd = amount("spent_usd");
    let spend_usd_per_day = amount("spend_usd_per_day");
    (expires_at.is_some()
        || remaining_usd.is_some()
        || spent_usd.is_some()
        || spend_usd_per_day.is_some())
    .then(|| ApiGrantObservation {
        observed_at: timestamp(observed_at),
        expires_at,
        remaining_usd,
        spent_usd,
        spend_usd_per_day,
    })
}
