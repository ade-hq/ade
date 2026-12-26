//! What a session tells of the limits beside what was read before (accounts.md 4.1).

use super::*;
use crate::wire::accounts::LimitSource;

const AT: i64 = 1_800_000_000_000;
const HOUR: i64 = 60 * 60 * 1000;

fn window(name: &str, used: u32, resets_at: i64) -> AccountLimitWindow {
    AccountLimitWindow {
        name: name.into(),
        model: None,
        used_percent: Some(Number::from(used)),
        resets_at: Some(timestamp(resets_at)),
        window_minutes: None,
        reached: used == 100,
        read_at: None,
    }
}

fn reading(windows: Vec<AccountLimitWindow>) -> AccountLimitReading {
    Policy::default().reading(LimitSource::ClaudeUsageControl, windows, true, AT - HOUR)
}

/// Event: the week ends in three hours and is refused. Its reset is as near as one of the five-hour
/// window, which runs to another time and was measured.
#[test]
fn a_weekly_refusal_near_its_end_is_not_the_five_hour_window() {
    let (session, week) = (AT + 2 * HOUR, AT + 3 * HOUR);
    let both = reading(vec![
        window("five_hour", 20, session),
        window("seven_day", 97, week),
    ]);
    let named = |before, reset| refused_window(before, reset, AT);
    assert_eq!(named(Some(&both), week), "seven_day");
    assert_eq!(named(Some(&both), week + 1000), "seven_day");
    assert_eq!(named(Some(&both), session), "five_hour");
    // The five-hour window was given a new end, and the week's is known.
    assert_eq!(named(Some(&both), AT + 4 * HOUR), "five_hour");

    // The status line of that session has told the five-hour window alone.
    let alone = reading(vec![window("five_hour", 20, session)]);
    assert_eq!(named(Some(&alone), week), "seven_day");
    assert_eq!(named(Some(&alone), session), "five_hour");
}

#[test]
fn without_a_reading_the_distance_of_the_reset_names_the_window() {
    assert_eq!(refused_window(None, AT + 3 * HOUR, AT), "five_hour");
    assert_eq!(refused_window(None, AT + 6 * HOUR, AT), "seven_day");
    // A window that has ended says nothing of the one that runs now.
    let ended = reading(vec![window("five_hour", 100, AT - HOUR)]);
    assert_eq!(refused_window(Some(&ended), AT + 3 * HOUR, AT), "five_hour");
}

#[test]
fn a_window_that_is_taken_over_keeps_the_time_at_which_it_was_read() {
    let first = reading(vec![
        window("five_hour", 20, AT + HOUR),
        window("seven_day", 60, AT + 48 * HOUR),
    ]);
    let kept = taken_over(Some(&first), |window| window.name == "seven_day");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].read_at.as_ref(), Some(&first.read_at));
    // Taken over once more, it is still as old as at first.
    let second = Policy::default().reading(LimitSource::ClaudeStatusline, kept, true, AT);
    let again = taken_over(Some(&second), |_| true);
    assert_eq!(again[0].read_at.as_ref(), Some(&first.read_at));
}
