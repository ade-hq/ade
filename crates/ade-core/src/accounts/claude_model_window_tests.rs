use super::{Outcome, control_windows, parse, parse_control};
use crate::wire::accounts::LimitSource;

#[test]
fn control_reader_keeps_the_reported_fable_name_with_zero_use() {
    let capture = include_bytes!("../../tests/fixtures/limits-parity/claude-get-usage.jsonl");
    let Outcome::Reading(LimitSource::ClaudeUsageControl, windows) =
        parse_control(Some(0), capture)
    else {
        panic!("expected the recorded control reply");
    };
    let fable = windows
        .iter()
        .find(|w| w.name == "seven_day_scoped.1")
        .unwrap();
    assert_eq!(fable.model.as_deref(), Some("Fable"));
    assert_eq!(
        fable
            .used_percent
            .as_ref()
            .and_then(serde_json::Number::as_u64),
        Some(0)
    );
}

#[test]
fn usage_command_keeps_the_model_from_the_nested_scope() {
    let capture = include_str!("../../tests/fixtures/claude/idle-usage.jsonl").replace(
        r#""model":{"display_name":"[redacted]"}"#,
        r#""model":{"display_name":"Fable"}"#,
    );
    let Outcome::Reading(LimitSource::ClaudeUsageCommand, windows) =
        parse(Some(0), capture.as_bytes())
    else {
        panic!("expected the recorded usage command reply");
    };
    let scoped = windows
        .iter()
        .find(|w| w.name == "seven_day_scoped.1")
        .unwrap();
    assert_eq!(scoped.model.as_deref(), Some("Fable"));
}

#[test]
fn missing_model_keeps_the_scoped_quota_window() {
    let capture = include_str!("../../tests/fixtures/limits-parity/claude-get-usage.jsonl")
        .replace(r#""display_name":"Fable","#, "");
    let windows = control_windows(capture.as_bytes()).unwrap();
    let scoped = windows
        .iter()
        .find(|w| w.name == "seven_day_scoped.1")
        .unwrap();
    assert!(scoped.model.is_none());
}
