use std::cell::Cell;

use super::*;

const TEXT: &[u8] = br#"{"choices":[{"delta":{"content":"Answer"}}]}"#;
const THINKING: &[u8] =
    br#"{"choices":[{"delta":{"thinking":"Plan","reasoning_content":"Reasoning"}}]}"#;
const REASONING: &[u8] = br#"{"choices":[{"delta":{"reasoning":"Step 1"}}]}"#;
const FINISH: &[u8] = br#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#;
const USAGE: &[u8] = br#"{"choices":[],"usage":{"completion_tokens":6}}"#;

#[test]
fn ade_789_role_and_empty_reply_reject_a_late_send_boundary() {
    let role = br#"{"choices":[{"delta":{"role":"assistant"}}]}"#;
    let empty = br#"{"choices":[{"delta":{"content":""}}]}"#;
    for first in [role.as_slice(), empty.as_slice()] {
        let time = Cell::new(50);
        let mut stream = StreamRecorder::new(|| Duration::from_millis(time.get()));
        assert!(!stream.read_chat_event(first, |_| panic!("no generation")));
        time.set(100);
        stream.request_sent();
        time.set(150);
        assert!(!stream.read_chat_event(TEXT, |_| {}));
        let result = stream.finish(StreamEnd::Stopped, TokenCoverage::Unknown);
        assert_eq!(result.measurements.time_to_first_word, None);
    }
}

#[test]
fn ade_789_both_reasoning_fields_are_one_piece_and_visible_text_stops_first_word_clock() {
    let time = Cell::new(100);
    let mut stream = StreamRecorder::new(|| Duration::from_millis(time.get()));
    stream.request_sent();
    time.set(125);
    let mut pieces = Vec::new();
    assert!(!stream.read_chat_event(THINKING, |piece| {
        pieces.push((piece.thinking, piece.text.map(str::to_owned)));
    }));
    time.set(375);
    assert!(!stream.read_chat_event(TEXT, |piece| {
        pieces.push((piece.thinking, piece.text.map(str::to_owned)));
    }));
    assert_eq!(
        pieces,
        vec![(true, None), (false, Some("Answer".to_owned()))]
    );
    assert!(!stream.read_chat_event(FINISH, |_| {}));
    assert!(!stream.read_chat_event(USAGE, |_| {}));
    assert!(stream.read_chat_event(b"[DONE]", |_| {}));
    let result = stream.finish(StreamEnd::Eof, TokenCoverage::Complete);
    assert_eq!(result.outcome, Outcome::Finished);
    assert_eq!(
        result.measurements.time_to_first_word,
        Some(Duration::from_millis(275))
    );
    assert!(result.measurements.thinking_observed);
    assert_eq!(result.measurements.engine.generated_tokens, Some(6));
    assert_eq!(result.measurements.tokens_per_second, Some(20.0));
}

#[test]
fn ade_789_reasoning_field_counts_as_thinking_before_first_word() {
    let time = Cell::new(100);
    let mut stream = StreamRecorder::new(|| Duration::from_millis(time.get()));
    stream.request_sent();
    time.set(125);
    let mut pieces = Vec::new();
    assert!(!stream.read_chat_event(REASONING, |piece| {
        pieces.push((piece.thinking, piece.text.map(str::to_owned)));
    }));
    time.set(375);
    assert!(!stream.read_chat_event(TEXT, |piece| {
        pieces.push((piece.thinking, piece.text.map(str::to_owned)));
    }));
    assert_eq!(
        pieces,
        vec![(true, None), (false, Some("Answer".to_owned()))]
    );
    assert!(!stream.read_chat_event(FINISH, |_| {}));
    assert!(!stream.read_chat_event(USAGE, |_| {}));
    assert!(stream.read_chat_event(b"[DONE]", |_| {}));
    let result = stream.finish(StreamEnd::Eof, TokenCoverage::Complete);
    assert_eq!(result.outcome, Outcome::Finished);
    assert!(result.measurements.thinking_observed);
    assert_eq!(
        result.measurements.time_to_first_word,
        Some(Duration::from_millis(275))
    );
    assert_eq!(result.measurements.tokens_per_second, Some(20.0));
}

#[test]
fn ade_789_malformed_and_oversized_events_interrupt_after_visible_text() {
    let mut oversized = TEXT.to_vec();
    oversized.resize(EVENT_LIMIT + 1, b' ');
    for broken in [b"{".as_slice(), oversized.as_slice()] {
        let time = Cell::new(100);
        let mut stream = StreamRecorder::new(|| Duration::from_millis(time.get()));
        stream.request_sent();
        time.set(150);
        assert!(!stream.read_chat_event(TEXT, |piece| {
            assert_eq!(piece.text, Some("Answer"));
        }));
        assert!(stream.read_chat_event(broken, |_| panic!("invalid event emitted text")));
        let result = stream.finish(StreamEnd::Eof, TokenCoverage::Unknown);
        assert_eq!(result.outcome, Outcome::Failed(FailureReason::Interrupted));
        assert_eq!(
            result.measurements.time_to_first_word,
            Some(Duration::from_millis(50))
        );
    }
}

#[test]
fn ade_789_a_backward_clock_invalidates_only_measurements_crossing_it() {
    for (times, first_word, generation_span, speed) in [
        (
            [90, 120, 140],
            None,
            Some(Duration::from_millis(50)),
            Some(100.0),
        ),
        ([150, 140, 180], Some(Duration::from_millis(50)), None, None),
    ] {
        let time = Cell::new(100);
        let mut stream = StreamRecorder::new(|| Duration::from_millis(time.get()));
        stream.request_sent();
        for event_time in times {
            time.set(event_time);
            assert!(!stream.read_chat_event(TEXT, |_| {}));
        }
        assert!(!stream.read_chat_event(FINISH, |_| {}));
        assert!(!stream.read_chat_event(USAGE, |_| {}));
        assert!(stream.read_chat_event(b"[DONE]", |_| {}));
        let result = stream.finish(StreamEnd::Eof, TokenCoverage::Complete);
        assert_eq!(result.outcome, Outcome::Finished);
        assert_eq!(result.measurements.time_to_first_word, first_word);
        assert_eq!(result.measurements.generation_span, generation_span);
        assert_eq!(result.measurements.tokens_per_second, speed);
    }
}

#[test]
fn ade_789_a_parsed_token_count_alone_does_not_prove_coverage() {
    let time = Cell::new(100);
    let mut stream = StreamRecorder::new(|| Duration::from_millis(time.get()));
    stream.request_sent();
    assert!(!stream.read_chat_event(TEXT, |_| {}));
    time.set(350);
    assert!(!stream.read_chat_event(TEXT, |_| {}));
    assert!(!stream.read_chat_event(FINISH, |_| {}));
    assert!(!stream.read_chat_event(USAGE, |_| {}));
    assert!(stream.read_chat_event(b"[DONE]", |_| {}));
    let result = stream.finish(StreamEnd::Eof, TokenCoverage::Unknown);
    assert_eq!(result.outcome, Outcome::Finished);
    assert_eq!(result.measurements.engine.generated_tokens, Some(6));
    assert_eq!(result.measurements.tokens_per_second, None);
}

#[test]
fn ade_789_speed_requires_streamed_tokens_to_match_engine_usage() {
    let first = br#"{"choices":[{"delta":{"reasoning":"Think"},"token_ids":[1,2]}]}"#;
    let last = br#"{"choices":[{"delta":{"content":"Answer"},"token_ids":[3,4,5,6]}]}"#;
    let suppressed = br#"{"choices":[{"delta":{},"token_ids":[5,6]}]}"#;
    let partial = br#"{"choices":[{"delta":{"content":"Answer"},"token_ids":[3,4]}]}"#;
    for (visible, hidden, expected) in [
        (last.as_slice(), None, Some(20.0)),
        (partial.as_slice(), Some(suppressed.as_slice()), None),
    ] {
        let time = Cell::new(100);
        let mut stream = StreamRecorder::new(|| Duration::from_millis(time.get()));
        assert!(!stream.read_chat_event(first, |piece| assert!(piece.thinking)));
        time.set(350);
        assert!(!stream.read_chat_event(visible, |_| {}));
        if let Some(hidden) = hidden {
            assert!(
                !stream.read_chat_event(hidden, |_| panic!("suppressed tokens are not a piece"))
            );
        }
        assert!(!stream.read_chat_event(FINISH, |_| {}));
        assert!(!stream.read_chat_event(USAGE, |_| {}));
        assert!(stream.read_chat_event(b"[DONE]", |_| {}));
        let result = stream.finish(StreamEnd::Eof, TokenCoverage::Counted);
        assert_eq!(result.measurements.tokens_per_second, expected);
    }
}

#[test]
fn ade_789_other_engine_model_or_launch_cannot_make_the_observed_load_warm() {
    let target = LoadIdentity {
        engine: EngineId::LlamaServer,
        model: "test-model".into(),
        launch: Uuid::from_u128(1),
    };
    let recorder = |engine| {
        WorkloadRecorder::new(
            WorkloadIdentity {
                version: V1.version,
                weights: None,
                context_tokens: None,
            },
            EngineMetadata {
                engine: Some(engine),
                ..EngineMetadata::default()
            },
            Provenance::Synthetic,
            || Duration::ZERO,
        )
    };
    let mut load = ObservedLoad::confirmed_load(target.clone());
    for unexpected in [
        LoadIdentity {
            engine: EngineId::Strata,
            ..target.clone()
        },
        LoadIdentity {
            model: "another-model".into(),
            ..target.clone()
        },
        LoadIdentity {
            launch: Uuid::from_u128(2),
            ..target.clone()
        },
    ] {
        let mut wrong_try = recorder(unexpected.engine);
        wrong_try.observe_try_on_load(&unexpected, &mut load);
        assert_eq!(
            wrong_try.finish(StreamEnd::Eof, None).load(),
            LoadState::Unknown
        );
    }
    let mut first = recorder(target.engine);
    first.observe_try_on_load(&target, &mut load);
    assert_eq!(first.finish(StreamEnd::Eof, None).load(), LoadState::Cold);
}
