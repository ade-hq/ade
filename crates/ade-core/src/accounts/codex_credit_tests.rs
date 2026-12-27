use serde_json::{Value, json};

use super::parse_limits;

fn captured() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/limits-parity/codex-rate-limits.json"
    ))
    .unwrap()
}

#[test]
fn recorded_balance_and_full_reset_expiry_survive_normalization() {
    let reading = parse_limits(captured()).unwrap();
    assert_eq!(reading.windows.len(), 1);
    assert_eq!(
        serde_json::to_value(reading.credits.unwrap()).unwrap(),
        json!({"balance": 635.711103, "unlimited": false, "has_credits": true})
    );
    assert_eq!(
        serde_json::to_value(reading.reset_grants.unwrap()).unwrap(),
        json!({"available_count": 1, "earliest_reported_expires_at": "2026-12-26T06:16:39.000Z"})
    );
}

#[test]
fn capped_details_do_not_lower_the_reported_count() {
    let mut report = captured();
    report["rateLimitResetCredits"]["availableCount"] = json!(3);
    let reading = parse_limits(report).unwrap();
    let grants = reading.reset_grants.unwrap();
    assert_eq!(grants.available_count, 3);
    assert!(grants.earliest_reported_expires_at.is_some());
}

#[test]
fn missing_metadata_and_reported_zero_are_distinct() {
    let mut report = captured();
    report["rateLimits"]["credits"] = Value::Null;
    report["rateLimitResetCredits"] = Value::Null;
    let reading = parse_limits(report.clone()).unwrap();
    assert!(reading.credits.is_none());
    assert!(reading.reset_grants.is_none());
    report["rateLimitResetCredits"] = json!({"availableCount":0,"credits":[]});
    let grants = parse_limits(report).unwrap().reset_grants.unwrap();
    assert_eq!(grants.available_count, 0);
    assert!(grants.earliest_reported_expires_at.is_none());
}
