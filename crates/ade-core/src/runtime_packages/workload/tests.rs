use std::cell::Cell;

use super::*;

// Replayed, synthetic fixtures based on the documented SSE data and NDJSON formats.
const LLAMA_ROLE: &[u8] = br#"{"choices":[{"delta":{"role":"assistant"}}]}"#;
const LLAMA_EMPTY: &[u8] = br#"{"choices":[{"delta":{"content":""}}]}"#;
const LLAMA_THINKING: &[u8] = br#"{"choices":[{"delta":{"reasoning_content":"Plan"}}]}"#;
const LLAMA_SPACE: &[u8] = br#"{"choices":[{"delta":{"content":" "}}]}"#;
const LLAMA_TEXT: &[u8] = br#"{"choices":[{"delta":{"content":"Repair leaks."}}]}"#;
const LLAMA_STOP: &[u8] = br#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#;
const LLAMA_CUT: &[u8] = br#"{"choices":[{"delta":null,"finish_reason":"length"}]}"#;
const LLAMA_USAGE: &[u8] = br#"{"choices":[],"usage":{"completion_tokens":6,"prompt_tokens_details":{"cached_tokens":7}},"timings":{"cache_n":5,"predicted_n":8,"prompt_ms":2.5,"predicted_ms":800}}"#;
const LLAMA_CUT_TIMING: &[u8] =
    br#"{"choices":[],"timings":{"cache_n":12,"predicted_n":256,"predicted_ms":950}}"#;
const LLAMA_DONE: &[u8] = b"[DONE]";

const OLLAMA_ROLE: &[u8] = br#"{"message":{"role":"assistant"},"done":false}"#;
const OLLAMA_EMPTY: &[u8] = br#"{"message":{"role":"assistant","content":""},"done":false}"#;
const OLLAMA_THINKING: &[u8] = br#"{"message":{"thinking":"Plan"},"done":false}"#;
const OLLAMA_TEXT: &[u8] =
    br#"{"message":{"role":"assistant","content":"Turn off the tap."},"done":false}"#;
const OLLAMA_STOP: &[u8] = br#"{"message":{"content":""},"done":true,"done_reason":"stop"}"#;
const OLLAMA_NORMAL_METRICS: &[u8] = br#"{"message":{"content":""},"done":true,"done_reason":"stop","eval_count":4,"total_duration":900000000,"load_duration":100000000,"prompt_eval_duration":2500000,"eval_duration":500000000,"prompt_eval_cached_count":0}"#;
const OLLAMA_CUT: &[u8] = br#"{"message":{"thinking":"More"},"done":true,"done_reason":"length","eval_count":256,"prompt_eval_cached_count":12}"#;

fn identity() -> WorkloadIdentity {
    WorkloadIdentity {
        version: V1.version,
        weights: Some(ModelWeights {
            first_sha256: [9; 32],
            remaining_sha256: vec![[10; 32]],
        }),
        context_tokens: NonZeroU32::new(4_096),
    }
}

fn replay(
    engine: EngineId,
    frames: &[(u64, &[u8])],
    end: StreamEnd,
    streamed_tokens: Option<u32>,
) -> WorkloadRecord {
    let time = Cell::new(100);
    let mut run = WorkloadRecorder::new(
        identity(),
        EngineMetadata {
            engine: Some(engine),
            ..EngineMetadata::default()
        },
        Provenance::Synthetic,
        || Duration::from_millis(time.get()),
    );
    run.request_sent();
    for &(millis, payload) in frames {
        time.set(millis);
        let terminal = match engine {
            EngineId::Ollama => run.read_ollama_line(payload),
            _ => run.read_chat_event(payload),
        };
        if terminal {
            break;
        }
    }
    run.finish(end, streamed_tokens)
}

#[test]
fn workload_v1_pins_the_messages_and_settings() {
    assert_eq!(
        V1,
        Workload {
            version: WorkloadVersion(NonZeroU32::MIN),
            system_message: "Write in plain English. Give only the requested answer.",
            user_message: "Write a numbered list of twelve ways to save water at home. Give one sentence per item.",
            max_generated_tokens: 256,
            temperature: 0.0,
            seed: 42,
            stream: true,
            think: false,
        }
    );
}

#[test]
fn llama_normal_stream_times_visible_text_and_all_generation() {
    let result = replay(
        EngineId::LlamaServer,
        &[
            (110, LLAMA_ROLE),
            (120, LLAMA_EMPTY),
            (400, LLAMA_THINKING),
            (500, LLAMA_SPACE),
            (900, LLAMA_TEXT),
            (1_400, LLAMA_THINKING),
            (1_500, LLAMA_STOP),
            (1_600, LLAMA_USAGE),
            (1_700, LLAMA_DONE),
        ],
        StreamEnd::Eof,
        Some(6),
    );
    assert_eq!(result.outcome(), Outcome::Finished);
    assert_eq!(result.engine().engine, Some(EngineId::LlamaServer));
    assert_eq!(
        *result.measurements(),
        Measurements {
            time_to_first_word: Some(Duration::from_millis(400)),
            generation_span: Some(Duration::from_secs(1)),
            tokens_per_second: Some(5.0),
            thinking_observed: true,
            engine: EngineMetrics {
                generated_tokens: Some(6),
                cached_prompt_tokens: Some(7),
                predicted_tokens: Some(8),
                prompt: Some(Duration::from_micros(2_500)),
                decode: Some(Duration::from_millis(800)),
                ..EngineMetrics::default()
            },
        }
    );
}

#[test]
fn ollama_normal_stream_uses_native_usage_and_keeps_reported_zero_cache() {
    let result = replay(
        EngineId::Ollama,
        &[
            (110, OLLAMA_ROLE),
            (120, OLLAMA_EMPTY),
            (150, OLLAMA_TEXT),
            (900, OLLAMA_TEXT),
            (1_000, OLLAMA_NORMAL_METRICS),
        ],
        StreamEnd::Eof,
        Some(4),
    );
    assert_eq!(result.outcome(), Outcome::Finished);
    assert_eq!(result.load(), LoadState::Unknown);
    assert_eq!(
        *result.measurements(),
        Measurements {
            time_to_first_word: Some(Duration::from_millis(50)),
            generation_span: Some(Duration::from_millis(750)),
            tokens_per_second: Some(4.0),
            thinking_observed: false,
            engine: EngineMetrics {
                generated_tokens: Some(4),
                cached_prompt_tokens: Some(0),
                predicted_tokens: None,
                prompt: Some(Duration::from_micros(2_500)),
                decode: Some(Duration::from_millis(500)),
                total: Some(Duration::from_millis(900)),
                load: Some(Duration::from_millis(100)),
            },
        }
    );
}

#[test]
fn cuts_keep_full_metrics_even_if_the_model_only_thought() {
    let llama = replay(
        EngineId::LlamaServer,
        &[
            (180, LLAMA_THINKING),
            (190, LLAMA_TEXT),
            (1_180, LLAMA_TEXT),
            (1_200, LLAMA_CUT),
            (1_210, LLAMA_CUT_TIMING),
            (1_220, LLAMA_DONE),
        ],
        StreamEnd::Eof,
        Some(256),
    );
    let ollama = replay(
        EngineId::Ollama,
        &[(180, OLLAMA_THINKING), (1_180, OLLAMA_CUT)],
        StreamEnd::Eof,
        Some(256),
    );
    assert_eq!(
        llama.measurements().time_to_first_word,
        Some(Duration::from_millis(90))
    );
    assert_eq!(ollama.measurements().time_to_first_word, None);
    for result in [llama, ollama] {
        assert_eq!(result.outcome(), Outcome::Cut);
        assert_eq!(result.measurements().tokens_per_second, Some(255.0));
        assert!(result.measurements().thinking_observed);
        assert_eq!(result.measurements().engine.cached_prompt_tokens, Some(12));
    }
}

#[test]
fn missing_usage_never_turns_text_into_a_token_count() {
    let llama = replay(
        EngineId::LlamaServer,
        &[
            (150, LLAMA_TEXT),
            (400, LLAMA_TEXT),
            (410, LLAMA_STOP),
            (420, LLAMA_DONE),
        ],
        StreamEnd::Eof,
        Some(2),
    );
    let ollama = replay(
        EngineId::Ollama,
        &[(150, OLLAMA_TEXT), (400, OLLAMA_TEXT), (410, OLLAMA_STOP)],
        StreamEnd::Eof,
        Some(2),
    );
    for result in [llama, ollama] {
        assert_eq!(result.outcome(), Outcome::Finished);
        assert_eq!(result.measurements().engine.generated_tokens, None);
        assert_eq!(result.measurements().engine.cached_prompt_tokens, None);
        assert_eq!(result.measurements().tokens_per_second, None);
    }
}

#[test]
fn user_stops_keep_only_the_available_partial_metrics() {
    let llama = replay(
        EngineId::LlamaServer,
        &[
            (200, LLAMA_TEXT),
            (
                450,
                br#"{"choices":[{"delta":{"content":"Catch rainwater."}}],"timings":{"predicted_n":6}}"#,
            ),
        ],
        StreamEnd::Stopped,
        Some(6),
    );
    let ollama = replay(
        EngineId::Ollama,
        &[(200, OLLAMA_TEXT), (450, OLLAMA_TEXT)],
        StreamEnd::Stopped,
        None,
    );
    assert_eq!(llama.measurements().tokens_per_second, Some(20.0));
    assert_eq!(ollama.measurements().tokens_per_second, None);
    for result in [llama, ollama] {
        assert_eq!(result.outcome(), Outcome::Stopped);
        assert_eq!(
            result.measurements().time_to_first_word,
            Some(Duration::from_millis(100))
        );
        assert_eq!(
            result.measurements().generation_span,
            Some(Duration::from_millis(250))
        );
    }
}

#[test]
fn failure_before_first_word_never_finishes_or_invents_time() {
    let llama = replay(
        EngineId::LlamaServer,
        &[
            (110, LLAMA_ROLE),
            (200, br#"{"error":{"message":"failed"}}"#),
        ],
        StreamEnd::Eof,
        None,
    );
    let ollama = replay(
        EngineId::Ollama,
        &[(110, OLLAMA_ROLE), (200, br#"{"error":"failed"}"#)],
        StreamEnd::Eof,
        None,
    );
    for result in [llama, ollama] {
        assert_eq!(result.outcome(), Outcome::Failed(FailureReason::Engine));
        assert_eq!(result.measurements().time_to_first_word, None);
        assert_eq!(result.measurements().generation_span, None);
    }
}

#[test]
fn eof_requires_terminal_marker_and_deadline_and_request_failures_stay_distinct() {
    for (engine, frames) in [
        (
            EngineId::LlamaServer,
            &[(150, LLAMA_TEXT), (170, LLAMA_CUT)],
        ),
        (
            EngineId::Ollama,
            &[
                (150, OLLAMA_TEXT),
                (170, br#"{"done":false,"done_reason":"length"}"#),
            ],
        ),
    ] {
        let interrupted = replay(engine, frames, StreamEnd::Eof, None);
        assert_eq!(
            interrupted.outcome(),
            Outcome::Failed(FailureReason::Interrupted)
        );
        assert_eq!(
            interrupted.measurements().time_to_first_word,
            Some(Duration::from_millis(50))
        );
        for reason in [FailureReason::Request, FailureReason::Deadline] {
            let result = replay(engine, &[], StreamEnd::Failed(reason), None);
            assert_eq!(result.outcome(), Outcome::Failed(reason));
            assert_eq!(result.measurements().time_to_first_word, None);
        }
    }
    let bare_done = replay(
        EngineId::LlamaServer,
        &[(150, LLAMA_TEXT), (170, LLAMA_DONE)],
        StreamEnd::Eof,
        None,
    );
    assert_eq!(
        bare_done.outcome(),
        Outcome::Failed(FailureReason::Interrupted)
    );
}

#[test]
fn throughput_requires_two_tokens_a_positive_span_and_matching_coverage() {
    let one_token: &[u8] = br#"{"done":true,"done_reason":"stop","eval_count":1}"#;
    for (last_text, report, streamed) in [
        (200, one_token, Some(1)),
        (150, OLLAMA_NORMAL_METRICS, Some(4)),
        (200, OLLAMA_NORMAL_METRICS, Some(3)),
        (200, OLLAMA_NORMAL_METRICS, None),
    ] {
        let result = replay(
            EngineId::Ollama,
            &[(150, OLLAMA_TEXT), (last_text, OLLAMA_TEXT), (300, report)],
            StreamEnd::Eof,
            streamed,
        );
        assert_eq!(result.outcome(), Outcome::Finished);
        assert_eq!(result.measurements().tokens_per_second, None);
    }
}

#[test]
fn reported_reasoning_with_no_thinking_pieces_invalidates_coverage() {
    let result = replay(
        EngineId::Strata,
        &[
            (150, LLAMA_TEXT),
            (400, LLAMA_TEXT),
            (450, LLAMA_STOP),
            (
                500,
                br#"{"choices":[],"usage":{"completion_tokens":4,"completion_tokens_details":{"reasoning_tokens":2}}}"#,
            ),
            (510, LLAMA_DONE),
        ],
        StreamEnd::Eof,
        Some(4),
    );
    assert_eq!(result.outcome(), Outcome::Finished);
    assert_eq!(result.measurements().engine.generated_tokens, Some(4));
    assert_eq!(result.measurements().tokens_per_second, None);
}

#[test]
fn send_boundary_is_explicit_and_cannot_be_backfilled_from_the_reply() {
    let time = Cell::new(100);
    let mut run = WorkloadRecorder::new(
        identity(),
        EngineMetadata::default(),
        Provenance::Synthetic,
        || Duration::from_millis(time.get()),
    );
    run.read_chat_event(LLAMA_TEXT);
    run.request_sent();
    time.set(150);
    run.read_chat_event(LLAMA_TEXT);
    let result = run.finish(StreamEnd::Stopped, None);
    assert_eq!(result.measurements().time_to_first_word, None);
    assert_eq!(
        result.measurements().generation_span,
        Some(Duration::from_millis(50))
    );
}

fn empty_try(provenance: Provenance) -> WorkloadRecorder<impl FnMut() -> Duration> {
    WorkloadRecorder::new(identity(), EngineMetadata::default(), provenance, || {
        Duration::ZERO
    })
}

#[test]
fn only_a_continuously_observed_load_classifies_its_first_and_later_tries() {
    let unknown = empty_try(Provenance::Synthetic).finish(StreamEnd::Eof, None);
    assert_eq!(unknown.load(), LoadState::Unknown);
    let target = LoadIdentity {
        engine: EngineId::LlamaServer,
        model: "test-model".into(),
        launch: Uuid::from_u128(1),
    };
    let recorder = || {
        WorkloadRecorder::new(
            identity(),
            EngineMetadata {
                engine: Some(target.engine),
                ..EngineMetadata::default()
            },
            Provenance::Synthetic,
            || Duration::ZERO,
        )
    };
    let mut load = ObservedLoad::confirmed_load(target.clone());
    let mut first = recorder();
    first.observe_try_on_load(&target, &mut load);
    first.observe_try_on_load(&target, &mut load);
    let mut later = recorder();
    later.observe_try_on_load(&target, &mut load);
    let reloaded_target = LoadIdentity {
        launch: Uuid::from_u128(2),
        ..target.clone()
    };
    let mut reloaded = recorder();
    reloaded.observe_try_on_load(
        &reloaded_target,
        &mut ObservedLoad::confirmed_load(reloaded_target.clone()),
    );
    assert_eq!(
        first.finish(StreamEnd::Stopped, None).load(),
        LoadState::Cold
    );
    assert_eq!(later.finish(StreamEnd::Eof, None).load(), LoadState::Warm);
    assert_eq!(
        reloaded.finish(StreamEnd::Eof, None).load(),
        LoadState::Cold
    );
}

#[test]
fn comparison_reports_model_runtime_and_load_differences_with_unknown_sides() {
    let ollama = LoadIdentity {
        engine: EngineId::Ollama,
        model: "left-model".into(),
        launch: Uuid::from_u128(1),
    };
    let llama = LoadIdentity {
        engine: EngineId::LlamaServer,
        model: "right-model".into(),
        launch: Uuid::from_u128(2),
    };
    let mut left = WorkloadRecorder::new(
        identity(),
        EngineMetadata {
            engine: Some(EngineId::Ollama),
            version: Some("0.40.22".into()),
            backend: None,
            card: None,
        },
        Provenance::Synthetic,
        || Duration::ZERO,
    );
    left.observe_try_on_load(&ollama, &mut ObservedLoad::confirmed_load(ollama.clone()));
    let mut right = WorkloadRecorder::new(
        WorkloadIdentity {
            weights: Some(ModelWeights {
                first_sha256: [9; 32],
                remaining_sha256: vec![[11; 32]],
            }),
            context_tokens: None,
            ..identity()
        },
        EngineMetadata {
            engine: Some(EngineId::LlamaServer),
            version: Some("b13361".into()),
            backend: Some(EngineBackend::Metal),
            card: None,
        },
        Provenance::Synthetic,
        || Duration::ZERO,
    );
    let mut load = ObservedLoad::confirmed_load(llama.clone());
    let mut previous = WorkloadRecorder::new(
        right.identity.clone(),
        right.engine.clone(),
        Provenance::Synthetic,
        || Duration::ZERO,
    );
    previous.observe_try_on_load(&llama, &mut load);
    right.observe_try_on_load(&llama, &mut load);
    let left = left.finish(StreamEnd::Stopped, None);
    let right = right.finish(StreamEnd::Eof, None);
    let pair = left.compare_with(&right).unwrap();
    assert_eq!(pair.records(), (&left, &right));
    assert!(!pair.same_model());
    use ComparisonField::{Backend, Card, Context, Engine, EngineVersion, Load, Weights};
    use DifferenceKind::{BothUnknown, Different, LeftUnknown, RightUnknown};
    assert_eq!(
        pair.differences(),
        &[
            (Weights, Different),
            (Context, RightUnknown),
            (Engine, Different),
            (EngineVersion, Different),
            (Backend, LeftUnknown),
            (Card, BothUnknown),
            (Load, Different),
        ]
        .map(|(field, kind)| ComparisonDifference { field, kind })
    );
}

#[test]
fn comparison_of_the_same_model_requires_both_identity_fields_known_and_equal() {
    let baseline = empty_try(Provenance::Synthetic).finish(StreamEnd::Eof, None);
    for (weights, context_tokens) in [
        (None, baseline.identity().context_tokens),
        (baseline.identity().weights.clone(), None),
        (baseline.identity().weights.clone(), NonZeroU32::new(8192)),
    ] {
        let candidate = WorkloadRecorder::new(
            WorkloadIdentity {
                weights,
                context_tokens,
                ..identity()
            },
            EngineMetadata::default(),
            Provenance::Synthetic,
            || Duration::ZERO,
        )
        .finish(StreamEnd::Eof, None);
        assert!(!baseline.compare_with(&candidate).unwrap().same_model());
    }
    assert!(baseline.compare_with(&baseline).unwrap().same_model());
}

#[test]
fn synthetic_provenance_survives_copy_and_blocks_comparison_with_live() {
    let synthetic = empty_try(Provenance::Synthetic).finish(StreamEnd::Stopped, None);
    let copy = synthetic.clone();
    let live = empty_try(Provenance::Live).finish(StreamEnd::Eof, None);
    assert_eq!(copy.provenance(), Provenance::Synthetic);
    assert_eq!(synthetic.compare_with(&copy).unwrap().records().1, &copy);
    assert_eq!(copy.compare_with(&live), Err(ComparisonRefusal::Provenance));
    let future_version = WorkloadRecorder::new(
        WorkloadIdentity {
            version: WorkloadVersion(NonZeroU32::new(2).unwrap()),
            ..identity()
        },
        EngineMetadata::default(),
        Provenance::Synthetic,
        || Duration::ZERO,
    )
    .finish(StreamEnd::Eof, None);
    assert_eq!(
        copy.compare_with(&future_version),
        Err(ComparisonRefusal::WorkloadVersion)
    );
}
