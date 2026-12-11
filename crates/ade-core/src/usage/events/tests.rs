//! The coalescing of `usage.changed` with a simulated clock, and its subscription filter.

use serde_json::Value;

use super::*;
use crate::{
    events::Hub,
    ipc::default_limits,
    wire::{common::Topic, events::SubscriptionData, session::SubscribeArgs},
};

const T0: i64 = 1_800_000_000_000;
const INTERVAL: i64 = 10_000;
const HOUR: i64 = 3_600_000;

fn commit(project: &str, first: i64, last: i64, account: Option<&str>) -> UsageCommit {
    UsageCommit {
        project_id: project.into(),
        first_hour: first,
        last_hour: last,
        account_id: account.map(str::to_owned),
    }
}

fn data(project: &str, first: i64, last: i64, accounts: &[&str]) -> UsageChangedData {
    UsageChangedData {
        project_id: project.into(),
        first_hour: timestamp(first),
        last_hour: timestamp(last),
        account_ids: accounts.iter().map(|id| (*id).to_owned()).collect(),
    }
}

#[test]
fn batches_three_seconds_apart_give_exactly_two_events_with_their_own_payloads() {
    let events = Coalescer::new(INTERVAL);
    let (h1, h2) = (T0 - 5 * HOUR, T0 - 2 * HOUR);
    assert_eq!(
        events.commit(&commit("p", h1, h1, Some("a1")), T0),
        Commit::Publish(data("p", h1, h1, &["a1"]))
    );
    assert_eq!(
        events.commit(&commit("p", h2, h2, Some("a2")), T0 + 3_000),
        Commit::Held
    );
    assert!(events.take_due(T0 + INTERVAL - 1).is_empty());
    assert_eq!(events.next_due(), Some(T0 + INTERVAL));
    assert_eq!(
        events.take_due(T0 + INTERVAL),
        vec![data("p", h2, h2, &["a2"])]
    );
    assert_eq!(events.next_due(), None);
    assert!(events.take_due(T0 + 5 * INTERVAL).is_empty());
}

#[test]
fn commits_held_at_three_and_six_seconds_go_out_as_one_event_with_their_union() {
    let events = Coalescer::new(INTERVAL);
    let (h1, h2, h3) = (T0 - 9 * HOUR, T0 - 4 * HOUR, T0 - 6 * HOUR);
    assert!(matches!(
        events.commit(&commit("p", h1, h1, Some("a1")), T0),
        Commit::Publish(_)
    ));
    assert_eq!(
        events.commit(&commit("p", h2, h2, Some("a2")), T0 + 3_000),
        Commit::Held
    );
    assert_eq!(
        events.commit(&commit("p", h3, h3, Some("a3")), T0 + 6_000),
        Commit::Held
    );
    assert_eq!(
        events.take_due(T0 + INTERVAL),
        vec![data("p", h3, h2, &["a2", "a3"])]
    );
}

#[test]
fn a_batch_twelve_seconds_after_the_first_event_goes_out_two_intervals_after_it() {
    let events = Coalescer::new(INTERVAL);
    let hour = T0 - HOUR;
    assert!(matches!(
        events.commit(&commit("p", hour, hour, Some("a1")), T0),
        Commit::Publish(_)
    ));
    assert_eq!(
        events.commit(&commit("p", hour, hour, Some("a2")), T0 + 3_000),
        Commit::Held
    );
    assert_eq!(events.take_due(T0 + INTERVAL).len(), 1);
    // The second event took its slot, T0 + INTERVAL, as the project's last.
    assert_eq!(
        events.commit(&commit("p", hour, hour, Some("a3")), T0 + 12_000),
        Commit::Held
    );
    assert_eq!(events.next_due(), Some(T0 + 2 * INTERVAL));
    assert!(events.take_due(T0 + 2 * INTERVAL - 1).is_empty());
    assert_eq!(
        events.take_due(T0 + 2 * INTERVAL),
        vec![data("p", hour, hour, &["a3"])]
    );
    // After a quiet interval a commit publishes at once again.
    assert!(matches!(
        events.commit(&commit("p", hour, hour, None), T0 + 3 * INTERVAL),
        Commit::Publish(event) if event.account_ids.is_empty()
    ));
}

#[test]
fn projects_are_coalesced_apart() {
    let events = Coalescer::new(INTERVAL);
    let hour = T0 - HOUR;
    assert!(matches!(
        events.commit(&commit("p", hour, hour, Some("a")), T0),
        Commit::Publish(_)
    ));
    assert!(matches!(
        events.commit(&commit("q", hour, hour, Some("a")), T0 + 1_000),
        Commit::Publish(_)
    ));
    assert_eq!(
        events.commit(&commit("p", hour, hour, Some("a")), T0 + 2_000),
        Commit::Held
    );
}

fn next(hub: &Hub, connection: crate::events::ConnectionId) -> Option<Value> {
    hub.next(connection)
        .map(|frame| serde_json::from_str(frame.text().expect("text frame")).unwrap())
}

fn subscribe(hub: &Hub, project: Option<&str>) -> crate::events::ConnectionId {
    let (connection, _) = hub.attach();
    hub.subscribe(
        connection,
        1,
        SubscribeArgs {
            topics: vec![Topic::Usage],
            cursor: None,
            project_id: project.map(str::to_owned),
            snapshot: None,
        },
        None,
    )
    .unwrap();
    assert!(next(hub, connection).is_some(), "the subscribe response");
    connection
}

#[test]
fn a_subscription_with_a_project_receives_only_its_events_and_one_without_receives_all() {
    let hub = Hub::new(
        "01a254bc-f780-7000-8000-5eed00000000".into(),
        default_limits(),
    );
    let same = subscribe(&hub, Some("p1"));
    let other = subscribe(&hub, Some("p2"));
    let all = subscribe(&hub, None);
    hub.publish(
        SubscriptionData::UsageChanged(data("p1", T0, T0, &["a"])),
        None,
    );
    let event = next(&hub, same).expect("the project's own event");
    assert_eq!(event["name"], "usage.changed");
    assert_eq!(event["data"]["project_id"], "p1");
    assert_eq!(event["data"]["account_ids"], serde_json::json!(["a"]));
    assert!(next(&hub, other).is_none());
    assert_eq!(
        next(&hub, all).expect("every project")["data"]["project_id"],
        "p1"
    );
}
