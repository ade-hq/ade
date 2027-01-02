use std::cell::Cell;

use super::*;

const TEXT: &[u8] = br#"{"choices":[{"delta":{"content":"Answer"}}]}"#;
const THINKING: &[u8] =
    br#"{"choices":[{"delta":{"thinking":"Plan","reasoning_content":"Reasoning"}}]}"#;
const REASONING: &[u8] = br#"{"choices":[{"delta":{"reasoning":"Step 1"}}]}"#;
const FINISH: &[u8] = br#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#;
const USAGE: &[u8] = br#"{"choices":[],"usage":{"completion_tokens":6}}"#;

fn recorder<F: FnMut() -> Duration>(engine: EngineId, clock: F) -> WorkloadRecorder<F> {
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
        clock,
    )
}

#[test]
fn ade_789_role_and_empty_reply_reject_a_late_send_boundary() {
    let role = br#"{"choices":[{"delta":{"role":"assistant"}}]}"#;
    let empty = br#"{"choices":[{"delta":{"content":""}}]}"#;
    for first in [role.as_slice(), empty.as_slice()] {
        let time = Cell::new(50);
        let mut run = recorder(EngineId::LlamaServer, || Duration::from_millis(time.get()));
        assert!(!run.read_chat_event(first));
        time.set(100);
        run.request_sent();
        time.set(150);
        assert!(!run.read_chat_event(TEXT));
        let result = run.finish(StreamEnd::Stopped, None);
        assert_eq!(result.measurements().time_to_first_word, None);
    }
}

#[test]
fn ade_789_both_reasoning_fields_are_one_piece_and_visible_text_stops_first_word_clock() {
    let time = Cell::new(100);
    let mut run = recorder(EngineId::LlamaServer, || Duration::from_millis(time.get()));
    run.request_sent();
    time.set(125);
    assert!(!run.read_chat_event(THINKING));
    time.set(375);
    assert!(!run.read_chat_event(TEXT));
    assert!(!run.read_chat_event(FINISH));
    assert!(!run.read_chat_event(USAGE));
    assert!(run.read_chat_event(b"[DONE]"));
    let result = run.finish(StreamEnd::Eof, Some(6));
    assert_eq!(result.outcome(), Outcome::Finished);
    assert_eq!(
        result.measurements().time_to_first_word,
        Some(Duration::from_millis(275))
    );
    assert!(result.measurements().thinking_observed);
    assert_eq!(result.measurements().engine.generated_tokens, Some(6));
    assert_eq!(result.measurements().tokens_per_second, Some(20.0));
}

#[test]
fn ade_789_reasoning_field_counts_as_thinking_before_first_word() {
    let time = Cell::new(100);
    let mut run = recorder(EngineId::Vllm, || Duration::from_millis(time.get()));
    run.request_sent();
    time.set(125);
    assert!(!run.read_chat_event(REASONING));
    time.set(375);
    assert!(!run.read_chat_event(TEXT));
    assert!(!run.read_chat_event(FINISH));
    assert!(!run.read_chat_event(USAGE));
    assert!(run.read_chat_event(b"[DONE]"));
    let result = run.finish(StreamEnd::Eof, Some(6));
    assert_eq!(result.outcome(), Outcome::Finished);
    assert!(result.measurements().thinking_observed);
    assert_eq!(
        result.measurements().time_to_first_word,
        Some(Duration::from_millis(275))
    );
    assert_eq!(result.measurements().tokens_per_second, Some(20.0));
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
        let mut run = recorder(EngineId::LlamaServer, || Duration::from_millis(time.get()));
        run.request_sent();
        for event_time in times {
            time.set(event_time);
            assert!(!run.read_chat_event(TEXT));
        }
        assert!(!run.read_chat_event(FINISH));
        assert!(!run.read_chat_event(USAGE));
        assert!(run.read_chat_event(b"[DONE]"));
        let result = run.finish(StreamEnd::Eof, Some(6));
        assert_eq!(result.outcome(), Outcome::Finished);
        assert_eq!(result.measurements().time_to_first_word, first_word);
        assert_eq!(result.measurements().generation_span, generation_span);
        assert_eq!(result.measurements().tokens_per_second, speed);
    }
}

#[test]
fn ade_789_other_engine_cannot_warm_an_observed_load() {
    let mut load = ObservedLoad::confirmed_load();
    let mut strata = recorder(EngineId::Strata, || Duration::ZERO);
    strata.observe_try_on_load(&mut load);
    let _ = strata.finish(StreamEnd::Eof, None);
    let mut llama = recorder(EngineId::LlamaServer, || Duration::ZERO);
    llama.observe_try_on_load(&mut load);
    assert_ne!(
        llama.finish(StreamEnd::Eof, None).load(),
        LoadState::Warm,
        "a try on Strata must never classify a LlamaServer load as warm"
    );
}
