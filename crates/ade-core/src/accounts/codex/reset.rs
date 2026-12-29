//! Codex app-server's banked reset inventory and consume response.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use ade_platform::Platform;
use chrono::{DateTime, Datelike};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{INITIALIZE, INITIALIZED, SendMark, probe};
use crate::store::AccountRecord;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Grant {
    pub(crate) id: String,
    pub(crate) expires_at: Option<i64>,
}

pub(in crate::accounts) struct Inventory {
    reported_count: u32,
    observed_at_secs: i64,
    grants: Vec<Grant>,
    complete_ids: Option<Vec<String>>,
}

impl Inventory {
    pub(super) fn read(value: &Value, reported_count: u32, observed_at_secs: i64) -> Self {
        let mut inventory = Self {
            reported_count,
            observed_at_secs,
            grants: Vec::new(),
            complete_ids: None,
        };
        let Some(details) = value["credits"].as_array() else {
            return inventory;
        };
        let mut ids = Vec::with_capacity(details.len());
        let mut complete = usize::try_from(reported_count).ok() == Some(details.len());
        for row in details {
            if row["status"] != "available" {
                complete = false;
                continue;
            }
            let Some(id) = row["id"].as_str().filter(|id| !id.trim().is_empty()) else {
                complete = false;
                continue;
            };
            ids.push(id.to_owned());
            if row["resetType"] == "codexRateLimits"
                && let Some(expires_at) = expiry(row)
            {
                inventory.grants.push(Grant {
                    id: id.to_owned(),
                    expires_at,
                });
            }
        }
        ids.sort_unstable();
        if ids.windows(2).any(|pair| pair[0] == pair[1]) {
            inventory.grants.clear();
        } else if complete {
            inventory.complete_ids = Some(ids);
        }
        inventory.grants.sort_unstable_by(|a, b| {
            (a.expires_at.unwrap_or(i64::MAX), a.id.as_str())
                .cmp(&(b.expires_at.unwrap_or(i64::MAX), b.id.as_str()))
        });
        inventory
    }

    pub(in crate::accounts) fn candidate(&self, now_secs: i64) -> Option<&Grant> {
        self.available(now_secs).next()
    }

    pub(in crate::accounts) fn contains(&self, grant: &Grant, now_secs: i64) -> bool {
        self.available(now_secs).any(|available| available == grant)
    }

    pub(in crate::accounts) fn absent_outcome(&self, grant: &Grant) -> Option<Outcome> {
        if !self.proves_absent(&grant.id) {
            return None;
        }
        Some(
            if grant
                .expires_at
                .is_some_and(|end| end <= self.observed_at_secs)
            {
                Outcome::Expired
            } else {
                Outcome::Reset
            },
        )
    }

    fn proves_absent(&self, id: &str) -> bool {
        self.complete_ids.as_ref().is_some_and(|ids| {
            ids.binary_search_by(|candidate| candidate.as_str().cmp(id))
                .is_err()
        })
    }

    fn available(&self, now_secs: i64) -> impl Iterator<Item = &Grant> {
        self.grants.iter().filter(move |grant| {
            self.reported_count > 0 && grant.expires_at.is_none_or(|end| end > now_secs)
        })
    }
}

fn expiry(row: &Value) -> Option<Option<i64>> {
    match row.get("expiresAt")? {
        Value::Null => Some(None),
        value => {
            let seconds = value.as_i64()?;
            let date = DateTime::from_timestamp(seconds, 0)?;
            (1970..=9999)
                .contains(&date.year())
                .then_some(Some(seconds))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Reset,
    NothingToReset,
    NoCredit,
    AlreadyRedeemed,
    NotSent,
    Expired,
    Unconfirmed,
}

pub(in crate::accounts) fn consume(
    platform: &Platform,
    row: &AccountRecord,
    timeout: Duration,
    credit_id: &str,
    key: Uuid,
) -> Outcome {
    let payload = json!({
        "id": 1,
        "method": "account/rateLimitResetCredit/consume",
        "params": {"creditId": credit_id, "idempotencyKey": key},
    });
    let mut request = payload.to_string();
    request.push('\n');
    // Keep the one-shot writer within its minimum pipe capacity, even if the peer stops reading.
    if INITIALIZE.len() + INITIALIZED.len() + request.len() > 512 {
        return Outcome::NotSent;
    }
    let begun = AtomicBool::new(false);
    let reply = probe(
        platform,
        row,
        row.canonical.as_path(),
        timeout,
        &request,
        Some(SendMark::Begun(&begun)),
    );
    if !begun.load(Ordering::Relaxed) {
        return Outcome::NotSent;
    }
    classify(reply.as_ref())
}

fn classify(reply: Option<&Value>) -> Outcome {
    match reply
        .and_then(|value| value.get("outcome"))
        .and_then(Value::as_str)
    {
        Some("reset") => Outcome::Reset,
        Some("nothingToReset") => Outcome::NothingToReset,
        Some("noCredit") => Outcome::NoCredit,
        Some("alreadyRedeemed") => Outcome::AlreadyRedeemed,
        _ => Outcome::Unconfirmed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_inventory_distinguishes_count_candidates_and_complete_absence() {
        let details = json!({
            "credits": [
                {"id": "later", "resetType": "codexRateLimits", "status": "available", "expiresAt": 300},
                {"id": "earlier", "resetType": "codexRateLimits", "status": "available", "expiresAt": 200},
                {"id": "undated", "resetType": "codexRateLimits", "status": "available", "expiresAt": null}
            ]
        });
        let capped = Inventory::read(&details, 4, 100);
        assert_eq!(
            capped.candidate(100).map(|grant| grant.id.as_str()),
            Some("earlier")
        );
        assert!(!capped.proves_absent("old"));

        let full = Inventory::read(&details, 3, 100);
        assert!(full.proves_absent("old"));
        assert!(!full.proves_absent("earlier"));
        assert_eq!(
            full.candidate(200).map(|grant| grant.id.as_str()),
            Some("later")
        );
        assert_eq!(
            full.candidate(300).map(|grant| grant.expires_at),
            Some(None)
        );

        let incomplete = json!({
            "credits": [
                {"resetType": "codexRateLimits", "status": "available", "expiresAt": 300},
                {"id": "unknown_date", "resetType": "codexRateLimits", "status": "available"},
                {"id": "redeeming", "resetType": "codexRateLimits", "status": "redeeming", "expiresAt": 300},
                {"id": "unknown_type", "resetType": "unknown", "status": "available", "expiresAt": 300}
            ]
        });
        let incomplete = Inventory::read(&incomplete, 4, 100);
        assert!(incomplete.candidate(100).is_none());
        assert!(!incomplete.proves_absent("old"));
        assert!(Inventory::read(&details, 0, 100).candidate(100).is_none());
        assert!(!Inventory::read(&json!({"credits": null}), 0, 100).proves_absent("old"));
        let empty = json!({"credits": []});
        assert!(Inventory::read(&empty, 0, 100).proves_absent("old"));

        let old = Grant {
            id: "old".into(),
            expires_at: Some(200),
        };
        assert_eq!(
            Inventory::read(&empty, 0, 199).absent_outcome(&old),
            Some(Outcome::Reset)
        );
        assert_eq!(
            Inventory::read(&empty, 0, 200).absent_outcome(&old),
            Some(Outcome::Expired)
        );
        assert_eq!(
            Inventory::read(&empty, 0, 201).absent_outcome(&old),
            Some(Outcome::Expired)
        );
        assert_eq!(Inventory::read(&details, 4, 201).absent_outcome(&old), None);
        let listed = Grant {
            id: "earlier".into(),
            expires_at: Some(200),
        };
        assert_eq!(
            Inventory::read(&details, 3, 201).absent_outcome(&listed),
            None
        );
        let undated = Grant {
            id: "old".into(),
            expires_at: None,
        };
        assert_eq!(
            Inventory::read(&empty, 0, 201).absent_outcome(&undated),
            Some(Outcome::Reset)
        );
    }

    #[test]
    fn codex_reset_outcomes_are_distinct_and_unknown_is_unconfirmed() {
        for (answer, expected) in [
            ("reset", Outcome::Reset),
            ("nothingToReset", Outcome::NothingToReset),
            ("noCredit", Outcome::NoCredit),
            ("alreadyRedeemed", Outcome::AlreadyRedeemed),
            ("expired", Outcome::Unconfirmed),
            ("futureResponse", Outcome::Unconfirmed),
        ] {
            assert_eq!(classify(Some(&json!({"outcome": answer}))), expected);
        }
        assert_eq!(classify(None), Outcome::Unconfirmed);
        assert_eq!(
            classify(Some(&json!({"outcome": false}))),
            Outcome::Unconfirmed
        );
        assert_eq!(
            serde_json::to_value(Outcome::Expired).unwrap(),
            json!("expired")
        );
    }
}
