//! A Qwen Code subscription's recorded 402 through the merged reader double, then read over
//! `usage.limits` (usage.md 2.2, 2.3 and 7, row S4-L1): the account's reading is the text-only
//! exhausted window, and it stays `fresh`.
//!
//! The double is `at_limit` of `move_by_hand.rs`: a real role start, the recorded session file,
//! and the `SessionStart`, `UserPromptSubmit` and `StopFailure` reports of the adapter.

use super::*;

fn usage_connection(fixture: &Fixture) -> Box<dyn IpcStream> {
    let mut connection = fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "agents", "usage"]);
    fixture.core.write(&mut *connection, &greeting);
    let welcome = fixture.core.read(&mut *connection);
    let mut granted: Vec<_> = welcome["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|feature| feature.as_str().unwrap().to_owned())
        .collect();
    granted.sort();
    assert_eq!(granted, ["accounts", "agents", "usage"], "{welcome}");
    connection
}

fn limits_of(fixture: &Fixture, connection: &mut dyn IpcStream, id: &Value) -> Value {
    let response = fixture
        .core
        .request(connection, 30, "usage.limits", json!({}));
    assert_eq!(response["ok"], true, "{response}");
    response["result"]["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["account_id"] == *id)
        .unwrap_or_else(|| panic!("no account {id} in {response}"))
        .clone()
}

#[test]
fn a_qwen_subscriptions_quota_error_is_a_fresh_reached_window_with_no_percent_and_no_reset() {
    let setup = at_limit(false, false);
    let mut connection = usage_connection(&setup.fixture);
    // The role is at its limit; the account's quota reading was written by the same report.
    let view = poll("the account's quota reading", || {
        let view = limits_of(&setup.fixture, &mut *connection, &setup.source);
        (view["reading"]["state"] != "none").then_some(view)
    });
    let reading = &view["reading"];
    assert_eq!(reading["state"], "fresh", "{view}");
    assert_eq!(reading["source"], "qwen_quota_error", "{view}");
    assert_eq!(reading["headline"], "quota", "{view}");
    let window = &reading["windows"][0];
    assert_eq!(window["name"], "quota", "{view}");
    assert_eq!(window["reached"], true, "{view}");
    assert!(window["used_percent"].is_null(), "{view}");
    assert!(window["ends_at"].is_null(), "{view}");
    assert_eq!(window["ends_by"], "none", "{view}");
    assert_eq!(window["state"], "current", "{view}");
    assert_eq!(reading["windows"].as_array().unwrap().len(), 1);
    assert_eq!(view["qwen_console_why"], "qwen_console_closed");

    let response = setup.fixture.core.request(
        &mut *connection,
        31,
        "account.qwen_console_report",
        json!({"account_id": setup.source, "report": {"state": "sign_in"}}),
    );
    assert_eq!(response["ok"], true, "{response}");
    let view = limits_of(&setup.fixture, &mut *connection, &setup.source);
    assert_eq!(view["qwen_console_why"], "qwen_console_sign_in");
    assert_eq!(view["reading"], *reading);
}
