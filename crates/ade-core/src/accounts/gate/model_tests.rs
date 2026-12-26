//! Which windows of a reading count for a start (accounts.md 4.4).

use serde_json::Number;

use super::*;
use crate::{
    supervisor::timestamp,
    wire::accounts::{LimitSource, LimitVerdict},
};

const AT: i64 = 1_800_000_000_000;

fn window(name: &str, model: Option<&str>, used: u32) -> AccountLimitWindow {
    AccountLimitWindow {
        name: name.into(),
        model: model.map(str::to_owned),
        used_percent: Some(Number::from(used)),
        resets_at: Some(timestamp(AT + 3_600_000)),
        window_minutes: None,
        reached: used == 100,
        read_at: None,
    }
}

/// `None`: adehq cannot tell, so the window counts for a start of the core's own and not for one
/// that somebody asked for.
fn limits(
    model: Option<&str>,
    kept: &[AccountModelOption],
    window_of: Option<&str>,
) -> Option<bool> {
    let model = Model::new(model, kept);
    let week = window("seven_day_scoped.1", window_of, 100);
    let (strict, asked) = (
        model.counts(&week, Unsure::Counts),
        model.counts(&week, Unsure::Passes),
    );
    (strict == asked).then_some(strict)
}

#[test]
fn a_window_of_one_model_limits_that_model_under_each_of_its_names() {
    for model in [
        "claude-fable-5-2",
        "fable",
        "fable[1m]",
        "claude-fable-5-2[1m]",
        "Fable",
    ] {
        assert_eq!(
            limits(Some(model), &[], Some("Fable")),
            Some(true),
            "{model}"
        );
    }
    for model in [
        "claude-opus-5-5",
        "opus",
        "opus[1m]",
        "sonnet",
        "claude-haiku-5-5",
    ] {
        assert_eq!(
            limits(Some(model), &[], Some("Fable")),
            Some(false),
            "{model}"
        );
    }
}

#[test]
fn what_adehq_cannot_tell_holds_only_a_start_of_its_own() {
    // No model, the mode with two of them, a name that nobody lists, and a window without a name
    // or with one that nobody lists.
    assert_eq!(limits(None, &[], Some("Fable")), None);
    assert_eq!(limits(Some("opusplan"), &[], Some("Fable")), None);
    assert_eq!(limits(Some("my-own-model"), &[], Some("Fable")), None);
    assert_eq!(limits(Some("opus"), &[], None), None);
    assert_eq!(limits(Some("opus"), &[], Some("Saga")), None);
}

#[test]
fn a_kept_list_says_what_an_alias_stands_for() {
    let kept = [AccountModelOption {
        id: "best".into(),
        resolved_id: Some("claude-fable-5-2".into()),
        display_name: Some("Best".into()),
        efforts: None,
        output_micros_per_mtok: None,
    }];
    assert_eq!(limits(Some("best"), &[], Some("Fable")), None);
    assert_eq!(limits(Some("best"), &kept, Some("Fable")), Some(true));
    assert_eq!(limits(Some("best"), &kept, Some("Opus")), Some(false));
}

#[test]
fn the_week_of_the_connected_apps_counts_for_no_start() {
    let apps = window(APPS_WEEK, None, 100);
    for unsure in [Unsure::Counts, Unsure::Passes] {
        assert!(!Model::new(None, &[]).counts(&apps, unsure));
        assert!(!Model::new(Some("opus"), &[]).counts(&apps, unsure));
    }
    assert!(!for_everyone(&apps));
}

#[test]
fn a_narrowed_reading_has_the_verdict_of_what_is_left_and_keeps_the_rest_aside() {
    let mut reading = AccountLimitReading {
        source: LimitSource::ClaudeUsageControl,
        read_at: timestamp(AT),
        verdict: LimitVerdict::Full,
        windows: vec![
            window("five_hour", None, 20),
            window("seven_day_scoped.1", Some("Fable"), 100),
        ],
        codex_credits: None,
        codex_reset_grants: None,
        incomplete: false,
        set_aside: Vec::new(),
    };
    let whole = reading.clone();
    let fable = Model::new(Some("fable"), &[]);
    narrow(Room(Some(90)), &mut reading, |one| {
        fable.counts(one, Unsure::Counts)
    });
    assert_eq!(reading, whole);
    let opus = Model::new(Some("opus"), &[]);
    narrow(Room(Some(90)), &mut reading, |one| {
        opus.counts(one, Unsure::Counts)
    });
    assert_eq!(reading.verdict, LimitVerdict::Room);
    assert_eq!(reading.windows, whole.windows[..1]);
    assert_eq!(reading.set_aside, whole.windows[1..]);
}
