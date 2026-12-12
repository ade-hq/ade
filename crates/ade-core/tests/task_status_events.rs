//! The rate limit behind status-only `task.updated` events (tasks.md 7.4):
//! changes that come only from an agent's state are coalesced to at most one
//! event per second per task. The pure coalescer is driven here by an explicit
//! test clock; the wiring through `terminal_changed`/`flush` is tested beside
//! the module (`tasks::status::tests`).

#[path = "../src/tasks/status/coalescer.rs"]
mod coalescer;

use coalescer::{COALESCE_MS, Coalescer, Observed};

/// A burst of flaps inside one second emits once (the leading edge); the
/// deferred change is released once the second has passed (the trailing one).
#[test]
fn agent_state_flapping_within_one_second_gives_one_event() {
    let coalescer = Coalescer::default();
    let at = 10_000;
    // The first change emits at once.
    assert_eq!(coalescer.observe("task", at), Observed::Emit);
    // Flaps within the same second are deferred, not emitted.
    assert!(matches!(
        coalescer.observe("task", at + 200),
        Observed::DeferNew(_)
    ));
    for step in [400, 600, 800] {
        assert_eq!(
            coalescer.observe("task", at + step),
            Observed::DeferExisting
        );
    }
    // The deferred change is released once the second has passed.
    assert!(coalescer.flush_one("task", at + COALESCE_MS));
    // Nothing further is pending.
    assert!(!coalescer.flush_one("task", at + 2 * COALESCE_MS));
    assert!(coalescer.flush(at + 2 * COALESCE_MS).is_empty());
}

/// The deferred release is due exactly one second after the leading emit.
#[test]
fn defer_new_returns_the_due_time() {
    let coalescer = Coalescer::default();
    assert_eq!(coalescer.observe("task", 5_000), Observed::Emit);
    assert_eq!(
        coalescer.observe("task", 5_300),
        Observed::DeferNew(5_000 + COALESCE_MS)
    );
    // Not due yet.
    assert!(!coalescer.flush_one("task", 5_999));
    // Due now.
    assert!(coalescer.flush_one("task", 6_000));
}

/// A change that arrives after the second has passed emits at once again.
#[test]
fn a_change_after_the_second_emits_again() {
    let coalescer = Coalescer::default();
    assert_eq!(coalescer.observe("task", 0), Observed::Emit);
    assert!(matches!(
        coalescer.observe("task", 500),
        Observed::DeferNew(_)
    ));
    assert_eq!(coalescer.observe("task", COALESCE_MS), Observed::Emit);
    assert!(coalescer.flush(2 * COALESCE_MS).is_empty());
}

/// Sustained flapping stays at or below one event per second.
#[test]
fn sustained_flapping_is_rate_limited_to_one_per_second() {
    let coalescer = Coalescer::default();
    let mut events = 0;
    // Flap every 100 ms for three seconds; a one-shot release runs each tick.
    for step in 0..30 {
        let at = step * 100;
        if coalescer.observe("task", at) == Observed::Emit {
            events += 1;
        }
        if coalescer.flush_one("task", at) {
            events += 1;
        }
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
    assert_eq!(coalescer.observe("a", 0), Observed::Emit);
    assert_eq!(coalescer.observe("b", 0), Observed::Emit);
    assert!(matches!(coalescer.observe("a", 100), Observed::DeferNew(_)));
    assert!(matches!(coalescer.observe("b", 100), Observed::DeferNew(_)));
    let mut due = coalescer.flush(COALESCE_MS);
    due.sort();
    assert_eq!(due, vec!["a".to_string(), "b".to_string()]);
}

/// Removing a task drops its deferred event (a closed or vanished task).
#[test]
fn remove_drops_a_tasks_deferred_event() {
    let coalescer = Coalescer::default();
    assert_eq!(coalescer.observe("task", 0), Observed::Emit);
    assert!(matches!(
        coalescer.observe("task", 100),
        Observed::DeferNew(_)
    ));
    coalescer.remove("task");
    assert!(!coalescer.flush_one("task", COALESCE_MS));
    assert!(coalescer.flush(COALESCE_MS).is_empty());
}
