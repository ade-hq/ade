use std::fs;

use serde_json::{Value, json};

use super::read;
use crate::{
    supervisor::{now, timestamp},
    usage::fixture::{AccountSpec, Fixture},
    wire::{
        accounts::{AccountClient, AccountKind, parse_limit_timestamp},
        usage::UsageLimitsArgs,
    },
};

const ID: &str = "01a254bc-f780-7000-8000-133000000004";
const SUBSCRIPTION: &str = "01a254bc-f780-7000-8000-133000000005";
const RECORDED: &str = include_str!("../../tests/fixtures/limits-parity/api-grants.json");

#[test]
fn recorded_grant_fields_reach_usage_limits_for_only_the_api_account() {
    let fixture = Fixture::new();
    let api = AccountSpec {
        kind: AccountKind::ApiKey,
        ..AccountSpec::new(ID, AccountClient::ClaudeCode, 1)
    };
    fixture.account(api);
    fixture.account(AccountSpec::new(SUBSCRIPTION, AccountClient::Codex, 2));
    let config = &fixture.service.platform.paths.dirs().config;
    fs::create_dir_all(config).unwrap();
    let mut records: Value = serde_json::from_str(RECORDED).unwrap();
    // Keep the test independent of the host's calendar.
    records[ID]["observed_at"] = json!(timestamp(now() - 1_000));
    records[SUBSCRIPTION] = records[ID].clone();
    fs::write(config.join("api-grants.json"), records.to_string()).unwrap();
    let accounts = fixture
        .service
        .usage_limits(&UsageLimitsArgs { project_id: None })
        .unwrap()
        .accounts;
    let grant = accounts
        .iter()
        .find(|account| account.account_id == ID)
        .unwrap()
        .api_grant
        .as_ref()
        .unwrap();
    assert_eq!(
        grant.expires_at.as_deref(),
        Some("2026-12-19T00:00:00.000Z")
    );
    assert_eq!(
        grant
            .remaining_usd
            .as_ref()
            .and_then(serde_json::Number::as_f64),
        Some(15.85)
    );
    assert_eq!(
        grant
            .spent_usd
            .as_ref()
            .and_then(serde_json::Number::as_f64),
        Some(184.14397)
    );
    assert_eq!(
        grant
            .spend_usd_per_day
            .as_ref()
            .and_then(serde_json::Number::as_f64),
        Some(8.66)
    );
    let subscription = accounts
        .iter()
        .find(|account| account.account_id == SUBSCRIPTION)
        .unwrap();
    assert!(subscription.api_grant.is_none());
}

#[test]
fn a_future_observation_does_not_supply_any_values() {
    let config = tempfile::tempdir().unwrap();
    fs::write(config.path().join("api-grants.json"), RECORDED).unwrap();
    let recorded = parse_limit_timestamp("2026-12-18T13:24:17.987Z").unwrap();
    assert!(read(config.path(), recorded - 1).is_empty());
    assert!(read(config.path(), recorded).contains_key(ID));
}

#[test]
fn a_budget_only_observation_keeps_zero_and_omits_negative_amounts() {
    let config = tempfile::tempdir().unwrap();
    let observed_at = "2026-12-18T13:24:17.987Z";
    let records = json!({
        (ID): {
            "observed_at": observed_at,
            "remaining_usd": 0,
            "spent_usd": -1
        }
    });
    fs::write(config.path().join("api-grants.json"), records.to_string()).unwrap();
    let grants = read(config.path(), parse_limit_timestamp(observed_at).unwrap());
    let grant = &grants[ID];
    assert_eq!(
        grant
            .remaining_usd
            .as_ref()
            .and_then(serde_json::Number::as_u64),
        Some(0)
    );
    assert!(grant.spent_usd.is_none());
}
