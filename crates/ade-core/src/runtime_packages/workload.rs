//! The fixed local model try and its core-only record (local-engines.md §12).

use std::{num::NonZeroU32, time::Duration};

use serde::{Deserialize, de::IgnoredAny};

use crate::wire::local_models::{EngineBackend, EngineId};

use super::serving::EVENT_LIMIT;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkloadVersion(pub NonZeroU32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Workload {
    pub version: WorkloadVersion,
    pub system_message: &'static str,
    pub user_message: &'static str,
    pub max_generated_tokens: u32,
    pub temperature: f32,
    pub seed: u32,
    pub stream: bool,
    pub think: bool,
}

/// A fresh chat with one answer, the model's template, no tools and no custom stop strings.
pub const V1: Workload = Workload {
    version: WorkloadVersion(NonZeroU32::MIN),
    system_message: "Write in plain English. Give only the requested answer.",
    user_message: "Write a numbered list of twelve ways to save water at home. Give one sentence per item.",
    max_generated_tokens: 256,
    temperature: 0.0,
    seed: 42,
    stream: true,
    think: false,
};

/// Digests of the actual weights in shard order. An unknown shard leaves the whole set unknown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelWeights {
    pub first_sha256: [u8; 32],
    pub remaining_sha256: Vec<[u8; 32]>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkloadIdentity {
    pub version: WorkloadVersion,
    pub weights: Option<ModelWeights>,
    pub context_tokens: Option<NonZeroU32>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EngineMetadata {
    pub engine: Option<EngineId>,
    pub version: Option<String>,
    pub backend: Option<EngineBackend>,
    pub card: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Provenance {
    Live,
    Synthetic,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LoadState {
    Cold,
    Warm,
    #[default]
    Unknown,
}

/// One witnessed, continuous residency of a model on an engine instance. The adapter drops it
/// on unload, model or instance change, or loss of observation. A residency snapshot is too late.
#[derive(Debug)]
pub struct ObservedLoad {
    next_try: LoadState,
}

impl ObservedLoad {
    pub fn confirmed_load() -> Self {
        Self {
            next_try: LoadState::Cold,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureReason {
    Request,
    Engine,
    Deadline,
    Interrupted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Finished,
    Cut,
    Stopped,
    Failed(FailureReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamEnd {
    Eof,
    Stopped,
    Failed(FailureReason),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EngineMetrics {
    pub generated_tokens: Option<u32>,
    pub cached_prompt_tokens: Option<u32>,
    /// Decode count from `timings.predicted_n`, which can differ from API usage.
    pub predicted_tokens: Option<u32>,
    pub prompt: Option<Duration>,
    pub decode: Option<Duration>,
    pub total: Option<Duration>,
    pub load: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurements {
    pub time_to_first_word: Option<Duration>,
    pub generation_span: Option<Duration>,
    pub tokens_per_second: Option<f64>,
    pub thinking_observed: bool,
    pub engine: EngineMetrics,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkloadRecord {
    identity: WorkloadIdentity,
    engine: EngineMetadata,
    provenance: Provenance,
    load: LoadState,
    outcome: Outcome,
    measurements: Measurements,
}

impl WorkloadRecord {
    pub fn identity(&self) -> &WorkloadIdentity {
        &self.identity
    }

    pub fn engine(&self) -> &EngineMetadata {
        &self.engine
    }

    pub fn provenance(&self) -> Provenance {
        self.provenance
    }

    pub fn load(&self) -> LoadState {
        self.load
    }

    pub fn outcome(&self) -> Outcome {
        self.outcome
    }

    pub fn measurements(&self) -> &Measurements {
        &self.measurements
    }

    pub fn compare_with<'a>(
        &'a self,
        other: &'a Self,
    ) -> Result<Comparison<'a>, ComparisonRefusal> {
        if self.identity.version != other.identity.version {
            return Err(ComparisonRefusal::WorkloadVersion);
        }
        if self.provenance != other.provenance {
            return Err(ComparisonRefusal::Provenance);
        }
        let differences = [
            compare_field(
                ComparisonField::Weights,
                self.identity.weights.as_ref(),
                other.identity.weights.as_ref(),
            ),
            compare_field(
                ComparisonField::Context,
                self.identity.context_tokens,
                other.identity.context_tokens,
            ),
            compare_field(
                ComparisonField::Engine,
                self.engine.engine,
                other.engine.engine,
            ),
            compare_field(
                ComparisonField::EngineVersion,
                self.engine.version.as_deref(),
                other.engine.version.as_deref(),
            ),
            compare_field(
                ComparisonField::Backend,
                self.engine.backend,
                other.engine.backend,
            ),
            compare_field(
                ComparisonField::Card,
                self.engine.card.as_deref(),
                other.engine.card.as_deref(),
            ),
            compare_field(
                ComparisonField::Load,
                (self.load != LoadState::Unknown).then_some(self.load),
                (other.load != LoadState::Unknown).then_some(other.load),
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok(Comparison {
            left: self,
            right: other,
            differences,
        })
    }
}

#[derive(Debug, PartialEq)]
pub struct Comparison<'a> {
    left: &'a WorkloadRecord,
    right: &'a WorkloadRecord,
    differences: Vec<ComparisonDifference>,
}

impl<'a> Comparison<'a> {
    pub fn records(&self) -> (&'a WorkloadRecord, &'a WorkloadRecord) {
        (self.left, self.right)
    }

    pub fn differences(&self) -> &[ComparisonDifference] {
        &self.differences
    }

    pub fn same_model(&self) -> bool {
        !self.differences.iter().any(|difference| {
            matches!(
                difference.field,
                ComparisonField::Weights | ComparisonField::Context
            )
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparisonRefusal {
    WorkloadVersion,
    Provenance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparisonField {
    Weights,
    Context,
    Engine,
    EngineVersion,
    Backend,
    Card,
    Load,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DifferenceKind {
    Different,
    LeftUnknown,
    RightUnknown,
    BothUnknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ComparisonDifference {
    pub field: ComparisonField,
    pub kind: DifferenceKind,
}

fn compare_field<T: PartialEq>(
    field: ComparisonField,
    left: Option<T>,
    right: Option<T>,
) -> Option<ComparisonDifference> {
    let kind = match (left, right) {
        (Some(left), Some(right)) if left == right => return None,
        (Some(_), Some(_)) => DifferenceKind::Different,
        (None, Some(_)) => DifferenceKind::LeftUnknown,
        (Some(_), None) => DifferenceKind::RightUnknown,
        (None, None) => DifferenceKind::BothUnknown,
    };
    Some(ComparisonDifference { field, kind })
}

/// Records one try. `clock` returns monotonic elapsed time from any fixed origin.
pub struct WorkloadRecorder<F> {
    identity: WorkloadIdentity,
    engine: EngineMetadata,
    provenance: Provenance,
    clock: F,
    load: LoadState,
    sent: Option<Duration>,
    first_visible: Option<Duration>,
    first_generated: Option<Duration>,
    last_generated: Option<Duration>,
    thinking_observed: bool,
    engine_metrics: EngineMetrics,
    completion_tokens: Option<u32>,
    usage_cache_tokens: Option<u32>,
    reported_reasoning_tokens: bool,
    finish_reason: Option<Outcome>,
    outcome: Option<Outcome>,
}

impl<F: FnMut() -> Duration> WorkloadRecorder<F> {
    pub fn new(
        identity: WorkloadIdentity,
        engine: EngineMetadata,
        provenance: Provenance,
        clock: F,
    ) -> Self {
        Self {
            identity,
            engine,
            provenance,
            clock,
            load: LoadState::Unknown,
            sent: None,
            first_visible: None,
            first_generated: None,
            last_generated: None,
            thinking_observed: false,
            engine_metrics: EngineMetrics::default(),
            completion_tokens: None,
            usage_cache_tokens: None,
            reported_reasoning_tokens: false,
            finish_reason: None,
            outcome: None,
        }
    }

    /// Call at the send boundary, after the entire request has been sent.
    pub fn request_sent(&mut self) {
        if self.outcome.is_none() && self.first_generated.is_none() {
            self.sent.get_or_insert_with(&mut self.clock);
        }
    }

    /// Claim this try's place in the load once, when the adapter can associate the two.
    pub fn observe_try_on_load(&mut self, load: &mut ObservedLoad) {
        if self.load == LoadState::Unknown {
            self.load = std::mem::replace(&mut load.next_try, LoadState::Warm);
        }
    }

    /// Read one complete SSE data payload from chat completions (also used by Strata).
    /// True means terminal. The caller owns SSE framing and timestamps each event on delivery.
    pub fn read_chat_event(&mut self, payload: &[u8]) -> bool {
        self.read(payload, Self::chat_event)
    }

    /// Read one complete native Ollama chat NDJSON line. True means terminal.
    pub fn read_ollama_line(&mut self, payload: &[u8]) -> bool {
        self.read(payload, Self::ollama_event)
    }

    /// Supply the engine-evidenced count for exactly the generation carried by the observed
    /// stream, if available. Counts that include suppressed tokens do not meet that condition.
    pub fn finish(self, end: StreamEnd, streamed_generated_tokens: Option<u32>) -> WorkloadRecord {
        let time_to_first_word = self
            .sent
            .zip(self.first_visible)
            .and_then(|(sent, first)| first.checked_sub(sent));
        let generation_span = self
            .first_generated
            .zip(self.last_generated)
            .and_then(|(first, last)| last.checked_sub(first));
        let tokens_per_second = self
            .engine_metrics
            .generated_tokens
            .filter(|count| Some(*count) == streamed_generated_tokens)
            .filter(|_| !self.reported_reasoning_tokens || self.thinking_observed)
            .filter(|count| *count >= 2)
            .zip(generation_span.filter(|span| !span.is_zero()))
            .map(|(count, span)| f64::from(count - 1) / span.as_secs_f64());
        let outcome = self.outcome.unwrap_or(match end {
            StreamEnd::Eof => Outcome::Failed(FailureReason::Interrupted),
            StreamEnd::Stopped => Outcome::Stopped,
            StreamEnd::Failed(reason) => Outcome::Failed(reason),
        });
        WorkloadRecord {
            identity: self.identity,
            engine: self.engine,
            provenance: self.provenance,
            load: self.load,
            outcome,
            measurements: Measurements {
                time_to_first_word,
                generation_span,
                tokens_per_second,
                thinking_observed: self.thinking_observed,
                engine: self.engine_metrics,
            },
        }
    }

    fn read(
        &mut self,
        payload: &[u8],
        parse: impl FnOnce(&mut Self, &[u8]) -> Result<(), FailureReason>,
    ) -> bool {
        if self.outcome.is_none() {
            let result = if payload.len() > EVENT_LIMIT {
                Err(FailureReason::Interrupted)
            } else {
                parse(self, payload)
            };
            if let Err(reason) = result {
                self.outcome = Some(Outcome::Failed(reason));
            }
        }
        self.outcome.is_some()
    }

    fn chat_event(&mut self, payload: &[u8]) -> Result<(), FailureReason> {
        if payload == b"[DONE]" {
            self.outcome = self.finish_reason;
            return self.outcome.map(|_| ()).ok_or(FailureReason::Interrupted);
        }
        let event: ChatEvent = decode(payload)?;
        if event.error.is_some() {
            return Err(FailureReason::Engine);
        }
        if let Some(usage) = event.usage {
            self.completion_tokens = usage.completion_tokens.or(self.completion_tokens);
            if let Some(details) = usage.prompt_tokens_details {
                self.usage_cache_tokens = details.cached_tokens.or(self.usage_cache_tokens);
            }
            if let Some(details) = usage.completion_tokens_details {
                self.reported_reasoning_tokens |= details.reasoning_tokens.unwrap_or(0) > 0;
            }
        }
        if let Some(timing) = event.timings {
            self.engine_metrics.predicted_tokens =
                timing.predicted_n.or(self.engine_metrics.predicted_tokens);
            self.engine_metrics.cached_prompt_tokens =
                timing.cache_n.or(self.engine_metrics.cached_prompt_tokens);
            self.engine_metrics.prompt =
                milliseconds(timing.prompt_ms).or(self.engine_metrics.prompt);
            self.engine_metrics.decode =
                milliseconds(timing.predicted_ms).or(self.engine_metrics.decode);
        }
        self.engine_metrics.generated_tokens = self
            .completion_tokens
            .or(self.engine_metrics.predicted_tokens);
        self.engine_metrics.cached_prompt_tokens = self
            .usage_cache_tokens
            .or(self.engine_metrics.cached_prompt_tokens);
        if let Some(choices) = event.choices {
            match choices.as_slice() {
                [] => {}
                [choice] if self.finish_reason.is_none() => {
                    if let Some(delta) = &choice.delta {
                        self.observe_piece(delta);
                    }
                    if let Some(reason) = choice.finish_reason.as_deref() {
                        self.finish_reason = Some(terminal_outcome(reason)?);
                    }
                }
                _ => return Err(FailureReason::Interrupted),
            }
        }
        Ok(())
    }

    fn ollama_event(&mut self, payload: &[u8]) -> Result<(), FailureReason> {
        let event: OllamaEvent = decode(payload)?;
        if event.error.is_some() {
            return Err(FailureReason::Engine);
        }
        if let Some(message) = &event.message {
            self.observe_piece(message);
        }
        self.engine_metrics.generated_tokens =
            event.eval_count.or(self.engine_metrics.generated_tokens);
        self.engine_metrics.cached_prompt_tokens = event
            .prompt_eval_cached_count
            .or(self.engine_metrics.cached_prompt_tokens);
        self.engine_metrics.prompt = event
            .prompt_eval_duration
            .map(Duration::from_nanos)
            .or(self.engine_metrics.prompt);
        self.engine_metrics.decode = event
            .eval_duration
            .map(Duration::from_nanos)
            .or(self.engine_metrics.decode);
        self.engine_metrics.total = event
            .total_duration
            .map(Duration::from_nanos)
            .or(self.engine_metrics.total);
        self.engine_metrics.load = event
            .load_duration
            .map(Duration::from_nanos)
            .or(self.engine_metrics.load);
        if event.done {
            let reason = event.done_reason.ok_or(FailureReason::Interrupted)?;
            self.outcome = Some(terminal_outcome(&reason)?);
        }
        Ok(())
    }

    fn observe_piece(&mut self, piece: &GeneratedPiece) {
        let visible = piece.content.as_ref().is_some_and(|text| !text.is_empty());
        let thinking = piece.thinking.as_ref().is_some_and(|text| !text.is_empty());
        if visible || thinking {
            let now = (self.clock)();
            self.first_generated.get_or_insert(now);
            self.last_generated = Some(now);
            if visible {
                self.first_visible.get_or_insert(now);
            }
            self.thinking_observed |= thinking;
        }
    }
}

fn terminal_outcome(reason: &str) -> Result<Outcome, FailureReason> {
    match reason {
        "stop" => Ok(Outcome::Finished),
        "length" => Ok(Outcome::Cut),
        _ => Err(FailureReason::Engine),
    }
}

fn decode<'a, T: Deserialize<'a>>(payload: &'a [u8]) -> Result<T, FailureReason> {
    serde_json::from_slice(payload).map_err(|_| FailureReason::Interrupted)
}

fn milliseconds(value: Option<f64>) -> Option<Duration> {
    Duration::try_from_secs_f64(value? / 1_000.0).ok()
}

#[derive(Deserialize)]
struct ChatEvent {
    choices: Option<Vec<ChatChoice>>,
    usage: Option<ChatUsage>,
    timings: Option<ChatTimings>,
    error: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct ChatChoice {
    delta: Option<GeneratedPiece>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct GeneratedPiece {
    content: Option<String>,
    #[serde(alias = "reasoning_content")]
    thinking: Option<String>,
}

#[derive(Deserialize)]
struct ChatUsage {
    completion_tokens: Option<u32>,
    prompt_tokens_details: Option<PromptTokens>,
    completion_tokens_details: Option<CompletionTokens>,
}

#[derive(Deserialize)]
struct PromptTokens {
    cached_tokens: Option<u32>,
}

#[derive(Deserialize)]
struct CompletionTokens {
    reasoning_tokens: Option<u32>,
}

#[derive(Deserialize)]
struct ChatTimings {
    cache_n: Option<u32>,
    predicted_n: Option<u32>,
    prompt_ms: Option<f64>,
    predicted_ms: Option<f64>,
}

#[derive(Deserialize)]
struct OllamaEvent {
    message: Option<GeneratedPiece>,
    #[serde(default)]
    done: bool,
    done_reason: Option<String>,
    eval_count: Option<u32>,
    prompt_eval_cached_count: Option<u32>,
    total_duration: Option<u64>,
    load_duration: Option<u64>,
    prompt_eval_duration: Option<u64>,
    eval_duration: Option<u64>,
    error: Option<IgnoredAny>,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod try_tests;
