use std::{cell::RefCell, rc::Rc};

use tokio::time;

use super::*;
use crate::{supervisor::timestamp, wire::worktrees::CleanupMode};

const HOUR: i64 = 3_600_000;

fn passed(at: i64) -> CleanupPass {
    CleanupPass {
        at: timestamp(at),
        mode: CleanupMode::Suggest,
        removed: 0,
        freed_bytes: Some(0),
        removable: 0,
        kept: Default::default(),
    }
}

#[test]
fn a_project_is_due_without_a_pass_and_a_day_after_the_last_one() {
    let now = 1_800_000_000_000;
    assert!(is_due(None, now), "after an update there is none");
    assert!(!is_due(Some(&passed(now)), now));
    assert!(!is_due(Some(&passed(now - 24 * HOUR)), now));
    assert!(is_due(Some(&passed(now - 24 * HOUR - 1)), now));
    assert!(is_due(Some(&passed(now + 1)), now), "the clock was changed");
    let unread = CleanupPass {
        at: "yesterday".into(),
        ..passed(now)
    };
    assert!(is_due(Some(&unread), now));
}

#[test]
fn many_closes_ask_for_one_pass_and_the_longest_wait_goes_first() {
    let mut waiting = Waiting::default();
    let start = Instant::now();
    let after = |seconds| start + Duration::from_secs(seconds);
    for second in 0..10 {
        waiting.closed("first", after(second));
    }
    waiting.closed("second", after(5));
    assert_eq!(waiting.next(after(9)).as_deref(), Some("first"));
    assert_eq!(waiting.next(after(9)).as_deref(), Some("second"));
    assert_eq!(waiting.next(after(9)), None);
}

/// Such a project stays due, so the look of every minute asks for it again.
#[test]
fn a_project_that_could_not_be_read_waits_an_hour_or_for_the_next_close() {
    let mut waiting = Waiting::default();
    let start = Instant::now();
    let after = |minutes: u64| start + Duration::from_secs(minutes * 60);
    waiting.failed("away".into(), start);
    for minute in 0..60 {
        waiting.due("away".into(), after(minute));
        assert_eq!(waiting.next(after(minute)), None, "minute {minute}");
    }
    assert_eq!(waiting.next(after(60)).as_deref(), Some("away"));

    waiting.failed("away".into(), after(60));
    waiting.closed("away", after(61));
    assert_eq!(waiting.next(after(61)).as_deref(), Some("away"));

    // The close came while the try still ran.
    waiting.closed("away", after(62));
    waiting.failed("away".into(), after(63));
    assert_eq!(waiting.next(after(63)).as_deref(), Some("away"));
}

/// The clock of these moments is the test's own, so none of them waits for a real second.
#[tokio::test(start_paused = true)]
async fn nothing_is_looked_at_in_the_first_ten_minutes_and_then_every_minute() {
    let cleanup = Cleanup::default();
    let start = time::Instant::now();
    // When each call came, and whether it was to look for projects that are due.
    let calls = Rc::new(RefCell::new(Vec::new()));
    let passes = cleanup.schedule(|look| {
        let calls = calls.clone();
        async move {
            let mut calls = calls.borrow_mut();
            calls.push((start.elapsed().as_secs(), look));
            // Each look finds one project, and after it none is left.
            look
        }
    });
    let closes = async {
        // A close in the first minutes waits with the rest. The look that comes then finds it.
        time::sleep(Duration::from_secs(60)).await;
        cleanup.asked.notify_one();
        time::sleep(Duration::from_secs(539)).await;
        assert!(calls.borrow().is_empty());
        time::sleep(Duration::from_secs(61)).await;
        // A later one does not wait for the next minute.
        time::sleep(Duration::from_secs(30)).await;
        calls.borrow_mut().clear();
        cleanup.asked.notify_one();
        time::sleep(Duration::from_secs(1)).await;
        assert_eq!(*calls.borrow(), [(690, false)]);
        calls.borrow_mut().clear();
        time::sleep(Duration::from_secs(100)).await;
        assert_eq!(
            *calls.borrow(),
            [(720, true), (720, false), (780, true), (780, false)]
        );
    };
    tokio::select! {
        () = passes => unreachable!("it runs as long as the core"),
        () = closes => {}
    }
}

/// Nobody else can start one while it runs, also not a close.
#[tokio::test(start_paused = true)]
async fn one_pass_ends_before_the_next_begins() {
    let cleanup = Cleanup::default();
    let running = Rc::new(RefCell::new((0, 0)));
    let passes = cleanup.schedule(|_| {
        let running = running.clone();
        async move {
            running.borrow_mut().0 += 1;
            assert_eq!(running.borrow().0, 1, "two passes at once");
            time::sleep(Duration::from_secs(90)).await;
            running.borrow_mut().0 -= 1;
            running.borrow_mut().1 += 1;
            false
        }
    });
    let closes = async {
        time::sleep(START).await;
        for _ in 0..20 {
            cleanup.asked.notify_one();
            time::sleep(Duration::from_secs(45)).await;
        }
    };
    tokio::select! {
        () = passes => unreachable!("it runs as long as the core"),
        () = closes => {}
    }
    assert!(running.borrow().1 > 5);
}
