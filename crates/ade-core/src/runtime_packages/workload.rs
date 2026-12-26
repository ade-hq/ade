//! Local answer measurements and the fixed workload's comparison record (local-engines.md §12).

use std::{num::NonZeroU32, time::Duration};

use serde::{Deserialize, de::IgnoredAny};
use uuid::Uuid;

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoadIdentity {
    pub engine: EngineId,
    pub model: String,
    pub launch: Uuid,
}

/// One witnessed, continuous residency of a model on an engine instance. The adapter drops it
/// on unload, model or instance change, or loss of observation. A residency snapshot is too late.
#[derive(Debug)]
pub struct ObservedLoad {
    identity: LoadIdentity,
    next_try: LoadState,
}

impl ObservedLoad {
    pub fn confirmed_load(identity: LoadIdentity) -> Self {
        Self {
            identity,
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

/// A measured try of the fixed workload.
pub struct WorkloadRecorder<F> {
    identity: WorkloadIdentity,
    engine: EngineMetadata,
    provenance: Provenance,
    load: LoadState,
    stream: StreamRecorder<F>,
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
            load: LoadState::Unknown,
            stream: StreamRecorder::new(clock),
        }
    }

    /// Call at the send boundary, after the entire request has been sent.
    pub fn request_sent(&mut self) {
        self.stream.request_sent();
    }

    /// Claim this try's place in the load once, when the adapter can associate the two.
    pub fn observe_try_on_load(&mut self, target: &LoadIdentity, load: &mut ObservedLoad) {
        if self.load == LoadState::Unknown
            && self.engine.engine == Some(target.engine)
            && *target == load.identity
        {
            self.load = std::mem::replace(&mut load.next_try, LoadState::Warm);
        }
    }

    /// Read one complete SSE data payload from chat completions (also used by Strata).
    /// True means terminal. The caller owns SSE framing and timestamps each event on delivery.
    pub fn read_chat_event(&mut self, payload: &[u8]) -> bool {
        self.stream.read_chat_event(payload, |_| {})
    }

    /// Read one complete native Ollama chat NDJSON line. True means terminal.
    pub fn read_ollama_line(&mut self, payload: &[u8]) -> bool {
        self.stream.read_ollama_line(payload, |_| {})
    }

    /// Supply the engine-evidenced count for exactly the generation carried by the observed
    /// stream, if available. Counts that include suppressed tokens do not meet that condition.
    pub fn finish(self, end: StreamEnd, streamed_generated_tokens: Option<u32>) -> WorkloadRecord {
        let result = self
            .stream
            .finish_with_count(end, streamed_generated_tokens);
        WorkloadRecord {
            identity: self.identity,
            engine: self.engine,
            provenance: self.provenance,
            load: self.load,
            outcome: result.outcome,
            measurements: result.measurements,
        }
    }
}

/// An observed piece of generation. Only visible answer text leaves the recorder.
pub struct ReplyPiece<'a> {
    pub text: Option<&'a str>,
    pub thinking: bool,
}

/// Whether the adapter has evidence that the engine's count covers exactly the observed stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenCoverage {
    Unknown,
    Complete,
    Counted,
}

/// The outcome and measurements of one stream, without a workload identity.
pub struct StreamResult {
    pub outcome: Outcome,
    pub measurements: Measurements,
}

/// Parses each reply once and measures its generation. The clock reads elapsed time from a
/// monotonic origin. The adapter owns framing, request lifetime and display of visible text.
pub struct StreamRecorder<F> {
    clock: F,
    sent: Option<Duration>,
    reply_started: bool,
    visible_started: bool,
    time_to_first_word: Option<Duration>,
    first_generated: Option<Duration>,
    last_generated: Option<Duration>,
    generation_clock_reversed: bool,
    thinking_observed: bool,
    engine_metrics: EngineMetrics,
    completion_tokens: Option<u32>,
    streamed_tokens: Option<u32>,
    usage_cache_tokens: Option<u32>,
    reported_reasoning_tokens: bool,
    finish_reason: Option<Outcome>,
    outcome: Option<Outcome>,
}

impl<F: FnMut() -> Duration> StreamRecorder<F> {
    pub fn new(clock: F) -> Self {
        Self {
            clock,
            sent: None,
            reply_started: false,
            visible_started: false,
            time_to_first_word: None,
            first_generated: None,
            last_generated: None,
            generation_clock_reversed: false,
            thinking_observed: false,
            engine_metrics: EngineMetrics::default(),
            completion_tokens: None,
            streamed_tokens: Some(0),
            usage_cache_tokens: None,
            reported_reasoning_tokens: false,
            finish_reason: None,
            outcome: None,
        }
    }

    /// Call when the sender has sent the entire request and before the first reply payload.
    pub fn request_sent(&mut self) {
        if !self.reply_started {
            self.sent.get_or_insert_with(&mut self.clock);
        }
    }

    pub(crate) fn request_sent_at(&mut self, sent: Duration) {
        if !self.reply_started {
            self.sent.get_or_insert(sent);
        }
    }

    /// Read one complete chat SSE payload. True means the stream reached a terminal state.
    pub fn read_chat_event(
        &mut self,
        payload: &[u8],
        mut on_piece: impl FnMut(ReplyPiece<'_>),
    ) -> bool {
        self.read(payload, |run, payload| {
            run.chat_event(payload, &mut on_piece)
        })
    }

    /// Read one complete native Ollama chat NDJSON line. True means terminal.
    pub fn read_ollama_line(
        &mut self,
        payload: &[u8],
        mut on_piece: impl FnMut(ReplyPiece<'_>),
    ) -> bool {
        self.read(payload, |run, payload| {
            run.ollama_event(payload, &mut on_piece)
        })
    }

    pub fn finish(self, end: StreamEnd, coverage: TokenCoverage) -> StreamResult {
        let covered_count = match coverage {
            TokenCoverage::Unknown => None,
            TokenCoverage::Complete => self.engine_metrics.generated_tokens,
            TokenCoverage::Counted => self.streamed_tokens,
        };
        self.finish_with_count(end, covered_count)
    }

    fn finish_with_count(
        self,
        end: StreamEnd,
        streamed_generated_tokens: Option<u32>,
    ) -> StreamResult {
        let generation_span = self
            .first_generated
            .zip(self.last_generated)
            .filter(|_| !self.generation_clock_reversed)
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
        StreamResult {
            outcome,
            measurements: Measurements {
                time_to_first_word: self.time_to_first_word,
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
        self.reply_started = true;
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

    fn chat_event(
        &mut self,
        payload: &[u8],
        on_piece: &mut impl FnMut(ReplyPiece<'_>),
    ) -> Result<(), FailureReason> {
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
                    if let Some(delta) = &choice.delta
                        && self.observe_piece(delta, on_piece)
                    {
                        let count =
                            choice.token_ids.as_ref().map(Vec::len).or_else(|| {
                                choice.logprobs.as_ref()?.content.as_ref().map(Vec::len)
                            });
                        if let Some(count) = count {
                            self.streamed_tokens = self
                                .streamed_tokens
                                .and_then(|n| n.checked_add(count.try_into().ok()?));
                        }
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

    fn ollama_event(
        &mut self,
        payload: &[u8],
        on_piece: &mut impl FnMut(ReplyPiece<'_>),
    ) -> Result<(), FailureReason> {
        let event: OllamaEvent = decode(payload)?;
        if event.error.is_some() {
            return Err(FailureReason::Engine);
        }
        if let Some(message) = &event.message {
            self.observe_piece(message, on_piece);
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

    fn observe_piece(
        &mut self,
        piece: &GeneratedPiece,
        on_piece: &mut impl FnMut(ReplyPiece<'_>),
    ) -> bool {
        let text = piece.content.as_deref().filter(|text| !text.is_empty());
        let thinking = piece
            .thinking
            .iter()
            .chain(piece.reasoning_content.iter())
            .chain(piece.reasoning.iter())
            .any(|text| !text.is_empty());
        if text.is_some() || thinking {
            let now = (self.clock)();
            self.generation_clock_reversed |= self.last_generated.is_some_and(|last| now < last);
            let first = *self.first_generated.get_or_insert(now);
            self.last_generated = Some(now);
            if text.is_some() && !self.visible_started {
                self.visible_started = true;
                self.time_to_first_word = self
                    .sent
                    .filter(|sent| !self.generation_clock_reversed && *sent <= first)
                    .and_then(|sent| now.checked_sub(sent));
            }
            self.thinking_observed |= thinking;
            on_piece(ReplyPiece { text, thinking });
            true
        } else {
            false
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
    token_ids: Option<Vec<IgnoredAny>>,
    logprobs: Option<ChoiceLogprobs>,
}

#[derive(Deserialize)]
struct ChoiceLogprobs {
    content: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
struct GeneratedPiece {
    content: Option<String>,
    thinking: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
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
