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

/// Fable's week, used up, without a reset.
fn fable(used: u32) -> AccountLimitWindow {
    AccountLimitWindow {
        model: Some("Fable".into()),
        resets_at: None,
        ..window("seven_day_scoped.1", used, AT)
    }
}

#[test]
fn a_kept_week_without_a_reset_is_not_renewed_by_the_readings_that_keep_it() {
    const DAY: i64 = 24 * HOUR;
    let room = Policy::default().room_percent;
    let mut before = reading(vec![fable(100)]);
    let read = before.read_at.clone();
    // A status line each day, and each keeps the week with its first time.
    for day in 1..7 {
        let at = AT - HOUR + day * DAY;
        let kept = kept_weeks(room, Some(&before), at);
        assert_eq!(kept.len(), 1, "day {day}");
        assert_eq!(kept[0].read_at.as_ref(), Some(&read));
        before = Policy::default().reading(LimitSource::ClaudeStatusline, kept, true, at);
    }
    let ended = AT - HOUR + 7 * DAY;
    assert!(kept_weeks(room, Some(&before), ended).is_empty());
}

#[test]
fn only_a_later_answer_on_the_model_disproves_a_used_up_week() {
    const MODEL: &str = "claude-fable-5-2";
    let ended =
        |window: &AccountLimitWindow, model: &str, at: i64| disproved(window, Some(AT), model, at);
    assert!(ended(&fable(100), MODEL, AT + 1));
    assert!(!ended(&fable(100), MODEL, AT));
    assert!(!ended(&fable(100), "claude-opus-5-5", AT + 1));
    // It has room for one more answer.
    assert!(!ended(&fable(93), MODEL, AT + 1));
    // It says nothing of the week of all models.
    assert!(!ended(&window("seven_day", 100, AT + HOUR), MODEL, AT + 1));
    let kept = AccountLimitWindow {
        read_at: Some(timestamp(AT - HOUR)),
        ..fable(100)
    };
    assert!(ended(&kept, MODEL, AT));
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
