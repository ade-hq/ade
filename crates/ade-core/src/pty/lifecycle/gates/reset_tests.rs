use super::*;
use crate::wire::accounts::{AccountLimitWindow, LimitSource};

const RESET: i64 = 1_800_000_000_000;
const FIVE_HOURS: i64 = 18_000_000;
const WEEK: i64 = 604_800_000;

fn window(name: &str, end: Option<i64>, minutes: u64) -> AccountLimitWindow {
    AccountLimitWindow {
        name: name.into(),
        model: None,
        used_percent: Some(0.into()),
        resets_at: end.map(crate::supervisor::timestamp),
        window_minutes: Some(minutes),
        reached: false,
    }
}

fn reading(at: i64, window: AccountLimitWindow) -> AccountLimitReading {
    AccountLimitReading {
        source: LimitSource::ClaudeUsageControl,
        read_at: crate::supervisor::timestamp(at),
        verdict: LimitVerdict::Room,
        windows: vec![window],
        codex_credits: None,
        codex_reset_grants: None,
        incomplete: false,
    }
}

#[test]
fn the_prompt_reset_matches_the_nearest_claude_window_within_a_minute() {
    fn name(sample: &AccountLimitReading) -> Option<&str> {
        crate::pty::lifecycle::moves::prompt_reset_window(sample, RESET, AccountClient::ClaudeCode)
    }

    let mut sample = reading(RESET - 1_000, window("five_hour", Some(RESET + 1_400), 300));
    sample.windows.extend([
        window("seven_day", Some(RESET + 12_000), 10_080),
        window("seven_day_scoped.fixture", Some(RESET), 10_080),
    ]);
    assert_eq!(name(&sample), Some("five_hour"), "the nearest main window");
    sample.windows[0].resets_at = Some(crate::supervisor::timestamp(RESET));
    assert_eq!(name(&sample), Some("five_hour"), "the exact main window");
    sample.windows[0].resets_at = Some(crate::supervisor::timestamp(RESET - 12_000));
    assert!(
        matches!(name(&sample), Some("five_hour" | "seven_day")),
        "either of the two equally near main windows"
    );
    sample.windows[0].resets_at = Some(crate::supervisor::timestamp(RESET + 60_000));
    sample.windows[1].resets_at = None;
    assert_eq!(name(&sample), None, "an entire minute is outside the match");
}

#[test]
fn fresh_claude_room_proves_an_idle_or_late_higher_window_reset() {
    let read_at = RESET + 30 * 60_000;
    for end in [None, Some(read_at + FIVE_HOURS + 60_000)] {
        let sample = reading(read_at, window("five_hour", end, 300));
        assert!(
            reading_proves_reset(&sample, Some(read_at), read_at, 60_000, RESET, "five_hour"),
            "Claude did not prove the reset with window end {end:?}"
        );
    }
}

#[test]
fn only_a_fresh_plausible_reading_of_the_departure_window_proves_its_reset() {
    let at = RESET + 300;
    let proved = |window, read_at, asked_at| {
        reading_proves_reset(
            &reading(read_at, window),
            Some(asked_at),
            at,
            60_000,
            RESET,
            "five_hour",
        )
    };
    let fresh = window("five_hour", Some(at + FIVE_HOURS), 300);
    assert!(proved(fresh.clone(), at, at));
    assert!(!proved(fresh, at, RESET), "the question preceded the reset");
    assert!(
        !proved(window("five_hour", Some(RESET + 1_400), 300), at, at),
        "the old window in a fresh reading"
    );
    assert!(
        !proved(window("seven_day", Some(at + WEEK), 10_080), at, at),
        "a different window in a fresh reading"
    );
    assert!(
        !proved(
            window("five_hour", Some(at + FIVE_HOURS + 60_001), 300),
            at,
            at
        ),
        "a window ending beyond the reading's length and tolerance"
    );
}

#[test]
fn codex_reset_proof_allows_seconds_of_drift_but_requires_a_known_length() {
    let at = RESET + 60_000;
    let end = RESET + WEEK + 8_100;
    let mut sample = reading(at, window("codex.secondary", Some(end), 10_080));
    sample.source = LimitSource::CodexAppServer;
    let proved = |sample: &AccountLimitReading| {
        reading_proves_reset(sample, Some(at), at, 60_000, RESET, "codex.secondary")
    };
    assert!(proved(&sample), "Codex's next weekly window started late");
    sample.windows[0].window_minutes = None;
    assert!(!proved(&sample), "Codex did not give the window length");
}
