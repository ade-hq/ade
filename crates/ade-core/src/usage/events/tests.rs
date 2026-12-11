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

/// What a commit decided: the events to publish, and whether something is held.
fn decided(events: &Coalescer, commit: &UsageCommit, now: i64) -> (Vec<UsageChangedData>, bool) {
    let outcome = events.commit(commit, now);
    (outcome.publish.into_iter().collect(), outcome.held)
}

#[test]
fn batches_three_seconds_apart_give_exactly_two_events_with_their_own_payloads() {
    let events = Coalescer::new(INTERVAL);
    let (h1, h2) = (T0 - 5 * HOUR, T0 - 2 * HOUR);
    assert_eq!(
        decided(&events, &commit("p", h1, h1, Some("a1")), T0),
        (vec![data("p", h1, h1, &["a1"])], false)
    );
    assert_eq!(
        decided(&events, &commit("p", h2, h2, Some("a2")), T0 + 3_000),
        (vec![], true)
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
    assert_eq!(
        decided(&events, &commit("p", h1, h1, Some("a1")), T0).0,
        vec![data("p", h1, h1, &["a1"])]
    );
    assert_eq!(
        decided(&events, &commit("p", h2, h2, Some("a2")), T0 + 3_000),
        (vec![], true)
    );
    assert_eq!(
        decided(&events, &commit("p", h3, h3, Some("a3")), T0 + 6_000),
        (vec![], true)
    );
    assert_eq!(
        events.take_due(T0 + INTERVAL),
        vec![data("p", h3, h2, &["a2", "a3"])]
    );
    assert_eq!(events.next_due(), None);
}

#[test]
fn a_batch_twelve_seconds_after_the_first_goes_out_two_intervals_after_it() {
    let events = Coalescer::new(INTERVAL);
    let (h1, h2, h3) = (T0 - 7 * HOUR, T0 - 5 * HOUR, T0 - 3 * HOUR);
    assert_eq!(
        decided(&events, &commit("p", h1, h1, Some("a1")), T0).0,
        vec![data("p", h1, h1, &["a1"])]
    );
    assert_eq!(
        decided(&events, &commit("p", h2, h2, Some("a2")), T0 + 3_000),
        (vec![], true)
    );
    // The flusher runs at the slot, so the second event goes out at T0 + INTERVAL.
    assert_eq!(
        events.take_due(T0 + INTERVAL),
        vec![data("p", h2, h2, &["a2"])]
    );
    // The third commit is 2 s after that event: it waits for the next slot.
    assert_eq!(
        decided(&events, &commit("p", h3, h3, Some("a3")), T0 + 12_000),
        (vec![], true)
    );
    assert_eq!(events.next_due(), Some(T0 + 2 * INTERVAL));
    assert!(events.take_due(T0 + 2 * INTERVAL - 1).is_empty());
    assert_eq!(
        events.take_due(T0 + 2 * INTERVAL),
        vec![data("p", h3, h3, &["a3"])]
    );
    // After a quiet interval a commit publishes at once again.
    assert_eq!(
        decided(&events, &commit("p", h3, h3, None), T0 + 3 * INTERVAL),
        (vec![data("p", h3, h3, &[])], false)
    );
}

#[test]
fn a_commit_that_beats_a_late_flusher_does_not_fold_into_the_batch_of_the_slot_before() {
    let events = Coalescer::new(INTERVAL);
    let (h1, h2, h3) = (T0 - 7 * HOUR, T0 - 5 * HOUR, T0 - 3 * HOUR);
    decided(&events, &commit("p", h1, h1, Some("a1")), T0);
    decided(&events, &commit("p", h2, h2, Some("a2")), T0 + 3_000);
    // No flush ran at T0 + INTERVAL. The third commit comes 2 s after that slot and takes the
    // lock first: the second batch goes out as its own event, now, and the third commit waits
    // an interval from that publication, for T0 + 22 s.
    assert_eq!(
        decided(&events, &commit("p", h3, h3, Some("a3")), T0 + 12_000),
        (vec![data("p", h2, h2, &["a2"])], true)
    );
    assert_eq!(events.next_due(), Some(T0 + 12_000 + INTERVAL));
    assert!(events.take_due(T0 + 12_000 + INTERVAL - 1).is_empty());
    assert_eq!(
        events.take_due(T0 + 12_000 + INTERVAL),
        vec![data("p", h3, h3, &["a3"])]
    );
    assert_eq!(events.next_due(), None);
}

#[test]
fn a_commit_long_after_a_missed_slot_sends_the_held_batch_alone_and_waits_an_interval() {
    let events = Coalescer::new(INTERVAL);
    let (h1, h2, h3) = (T0 - 7 * HOUR, T0 - 5 * HOUR, T0 - 3 * HOUR);
    decided(&events, &commit("p", h1, h1, Some("a1")), T0);
    decided(&events, &commit("p", h2, h2, Some("a2")), T0 + 3_000);
    // 25 s on, the held batch's slot (T0 + 10 s) is long past and the flusher has not run. One
    // payload goes out now, and the commit's own waits an interval after it: never both at once.
    assert_eq!(
        decided(&events, &commit("p", h3, h3, Some("a3")), T0 + 25_000),
        (vec![data("p", h2, h2, &["a2"])], true)
    );
    assert_eq!(events.next_due(), Some(T0 + 35_000));
    assert!(events.take_due(T0 + 34_999).is_empty());
    assert_eq!(
        events.take_due(T0 + 35_000),
        vec![data("p", h3, h3, &["a3"])]
    );
    assert_eq!(events.next_due(), None);
}

#[test]
fn a_late_flusher_spaces_the_next_slot_from_its_own_publication() {
    let events = Coalescer::new(INTERVAL);
    let (h1, h2, h3) = (T0 - 7 * HOUR, T0 - 5 * HOUR, T0 - 3 * HOUR);
    decided(&events, &commit("p", h1, h1, Some("a1")), T0);
    decided(&events, &commit("p", h2, h2, Some("a2")), T0 + 3_000);
    // The flusher runs 4 s late: the second event goes out at T0 + 14 s, and a commit 1 s later
    // waits until T0 + 24 s, not T0 + 20 s.
    assert_eq!(
        events.take_due(T0 + 14_000),
        vec![data("p", h2, h2, &["a2"])]
    );
    assert_eq!(
        decided(&events, &commit("p", h3, h3, Some("a3")), T0 + 15_000),
        (vec![], true)
    );
    assert_eq!(events.next_due(), Some(T0 + 24_000));
}

#[test]
fn projects_are_coalesced_apart() {
    let events = Coalescer::new(INTERVAL);
    let hour = T0 - HOUR;
    assert!(
        !decided(&events, &commit("p", hour, hour, Some("a")), T0)
            .0
            .is_empty()
    );
    assert!(
        !decided(&events, &commit("q", hour, hour, Some("a")), T0 + 1_000)
            .0
            .is_empty()
    );
    assert_eq!(
        decided(&events, &commit("p", hour, hour, Some("a")), T0 + 2_000),
        (vec![], true)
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

fn seen(hub: &Hub, connection: crate::events::ConnectionId) -> Vec<(String, String, Vec<String>)> {
    let mut seen = Vec::new();
    while let Some(event) = next(hub, connection) {
        assert_eq!(event["name"], "usage.changed");
        let data = &event["data"];
        seen.push((
            data["first_hour"].as_str().unwrap().to_owned(),
            data["last_hour"].as_str().unwrap().to_owned(),
            serde_json::from_value(data["account_ids"].clone()).unwrap(),
        ));
    }
    seen
}

#[test]
fn the_service_delivers_in_the_order_it_decides_whether_or_not_the_flusher_is_late() {
    let service = crate::usage::fixture::Fixture::new().service;
    let hub = &service.hub;
    let all = subscribe(hub, None);
    let (h1, h2, h3, h4) = (T0 - 9 * HOUR, T0 - 7 * HOUR, T0 - 5 * HOUR, T0 - 3 * HOUR);
    let at = |millis: i64| move || millis;
    let own = |hour: i64, accounts: &[&str]| {
        (
            timestamp(hour),
            timestamp(hour),
            accounts
                .iter()
                .map(|id| (*id).to_owned())
                .collect::<Vec<_>>(),
        )
    };
    let send = |hour: i64, account: &str, millis: i64| {
        service.usage_commit_at(&commit("p", hour, hour, Some(account)), &at(millis))
    };

    assert!(!send(h1, "a1", T0));
    assert!(send(h2, "a2", T0 + 3_000));
    assert_eq!(seen(hub, all), [own(h1, &["a1"])]);
    // The flusher is late: the third commit decides first, and the second batch still goes
    // out before it, as its own event, alone. The third waits an interval from that event.
    assert!(send(h3, "a3", T0 + 12_000));
    assert_eq!(seen(hub, all), [own(h2, &["a2"])]);
    assert!(!service.usage_flush_at(&at(T0 + 12_000 + INTERVAL - 1)));
    assert!(service.usage_flush_at(&at(T0 + 12_000 + INTERVAL)));
    assert_eq!(seen(hub, all), [own(h3, &["a3"])]);
    // A commit after a quiet interval publishes at once.
    assert!(!send(h4, "a4", T0 + 4 * INTERVAL));
    assert_eq!(seen(hub, all), [own(h4, &["a4"])]);
}
