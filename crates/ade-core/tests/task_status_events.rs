//! Status-only `task.updated` events (tasks.md 7.4): changes that come only
//! from an agent's state are coalesced to at most one event per second per
//! task. The coalescer is driven here by an explicit test clock.

#[path = "../src/tasks/status/coalescer.rs"]
mod coalescer;

use coalescer::{COALESCE_MS, Coalescer};

/// One event for a burst of flaps inside a single second, then one deferred
/// event once the second has passed.
#[test]
fn agent_state_flapping_within_one_second_gives_one_event() {
    let coalescer = Coalescer::default();
    let mut events = 0;
    let at = 10_000;
    // The first state change emits at once (the leading edge).
    if coalescer.observe("task", at) {
        events += 1;
    }
    // Several flaps within the same second are coalesced, not emitted.
    for step in 1..=6 {
        if coalescer.observe("task", at + step * 100) {
            events += 1;
        }
    }
    assert_eq!(events, 1, "flapping within one second emits once");
    // The deferred change is released once the second has passed.
    assert_eq!(coalescer.flush(at + COALESCE_MS), vec!["task".to_string()]);
    // Nothing further is pending.
    assert!(coalescer.flush(at + 2 * COALESCE_MS).is_empty());
}

/// A change that arrives after the second has passed emits at once again.
#[test]
fn a_change_after_the_second_emits_again() {
    let coalescer = Coalescer::default();
    assert!(coalescer.observe("task", 0));
    assert!(!coalescer.observe("task", 500));
    assert!(coalescer.observe("task", COALESCE_MS));
    assert!(coalescer.flush(2 * COALESCE_MS).is_empty());
}

/// Sustained flapping stays at or below one event per second.
#[test]
fn sustained_flapping_is_rate_limited_to_one_per_second() {
    let coalescer = Coalescer::default();
    let mut events = 0;
    // Flap every 100 ms for three seconds; a periodic flush runs each tick.
    for step in 0..30 {
        let at = step * 100;
        if coalescer.observe("task", at) {
            events += 1;
        }
        events += coalescer.flush(at).len();
    }
    assert!(events >= 1, "the first change emits");
    assert!(
        events <= 3,
        "at most one per second over three seconds: {events}"
    );
}

/// Tasks are coalesced independently.
#[test]
fn tasks_are_coalesced_independently() {
    let coalescer = Coalescer::default();
    assert!(coalescer.observe("a", 0));
    assert!(coalescer.observe("b", 0));
    assert!(!coalescer.observe("a", 100));
    assert!(!coalescer.observe("b", 100));
    let mut due = coalescer.flush(COALESCE_MS);
    due.sort();
    assert_eq!(due, vec!["a".to_string(), "b".to_string()]);
}

/// Only a flip of the holder's working state notifies; a repeated state (a
/// title or attach publish) does not.
#[test]
fn working_state_flip_gates_notification() {
    let coalescer = Coalescer::default();
    assert!(coalescer.working_changed("t", true));
    assert!(!coalescer.working_changed("t", true));
    assert!(coalescer.working_changed("t", false));
    assert!(!coalescer.working_changed("t", false));
    assert!(coalescer.working_changed("other", false));
}

/// Removing a task drops its deferred event (a closed or vanished task).
#[test]
fn remove_drops_a_tasks_deferred_event() {
    let coalescer = Coalescer::default();
    assert!(coalescer.observe("task", 0));
    assert!(!coalescer.observe("task", 100));
    coalescer.remove("task");
    assert!(coalescer.flush(COALESCE_MS).is_empty());
}
