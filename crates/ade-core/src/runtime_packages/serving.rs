//! Types and the answer reader that every managed serving adapter shares (local-engines.md 5).
//! The names are those of the Strata bridge, which uses them from 27-A (local-engines.md 5.2).

use std::time::Duration;

use serde::{Deserialize, Serialize, de::IgnoredAny};
use serde_json::Value;

use super::Failure;

/// An answer that sends nothing for this long is interrupted.
pub const SILENCE_BOUND: Duration = Duration::from_secs(120);
/// The largest server-sent event of an answer.
pub const EVENT_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuStatus {
    /// No live evidence on this OS, backend and card. Compatibility decides which actions fit.
    VerificationPending,
}

/// The GPU status of one platform, backend and card (local-engines.md 3).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct GpuProfile {
    pub platform: &'static str,
    pub backend: &'static str,
    pub card: &'static str,
    /// Whether ADE has a reviewed package for this profile.
    pub packaged: bool,
    pub status: GpuStatus,
}

/// What an adapter reports when serving fails. An adapter's own failures wrap this.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ServingError {
    InvalidSettings,
    Runtime {
        failure: Failure,
    },
    /// A chosen card has too little memory for the model and what is kept free at the start
    /// (local-engines.md 5.1, Card memory).
    GpuMemoryShortage {
        device: String,
        /// What must be free, with what is kept free at the start.
        required: u64,
        /// The words of the refusal say "about" before `required` while this is true.
        required_is_estimate: bool,
        available: u64,
        total: u64,
    },
    /// The memory of a chosen card cannot be read, and unknown never counts as enough
    /// (local-engines.md 2.2).
    GpuMemoryUnknown {
        device: String,
    },
    /// The launch names an engine outside the active package.
    EngineMismatch,
    /// Nothing is serving, or another instance answers on the address.
    NotServing,
    Request,
    /// The stream failed or ended before its final event. The text so far is incomplete.
    Interrupted,
}

impl From<Failure> for ServingError {
    fn from(failure: Failure) -> Self {
        Self::Runtime { failure }
    }
}

/// The reviewed build that the attested instance was launched with.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EffectiveBackend {
    pub platform: String,
    pub backend: String,
    pub variant: String,
    pub gpu: GpuStatus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelReadiness {
    Ready,
    /// The server answers and loads the model with the next request.
    Unloaded,
    Unknown,
}

/// What the attested instance reports now. The devices are sensor readings of the host.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Telemetry {
    pub backend: EffectiveBackend,
    pub model: String,
    pub readiness: ModelReadiness,
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Device {
    pub index: Option<u32>,
    pub name: Option<String>,
    #[serde(rename(deserialize = "mem_used"))]
    pub used_bytes: Option<f64>,
    #[serde(rename(deserialize = "mem_total"))]
    pub total_bytes: Option<f64>,
}

/// One piece of a streamed answer, in the order the server sent it.
#[derive(Debug, PartialEq)]
pub enum AnswerDelta<'event> {
    Text(&'event str),
    /// One element of `delta.tool_calls`, for the engine's own parser.
    ToolCall(&'event Value),
    /// The `finish_reason` of a choice, after its pieces. `length` means the token limit cut the
    /// answer, so the adapter reports it as cut, never as complete (local-engines.md 5).
    Finish(&'event str),
}

#[derive(Deserialize)]
struct ChatEvent {
    #[serde(default, deserialize_with = "null_as_default")]
    choices: Vec<ChatChoice>,
    error: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct ChatChoice {
    #[serde(default, deserialize_with = "null_as_default")]
    delta: ChatDelta,
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct ChatDelta {
    content: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    tool_calls: Vec<Value>,
}

/// Servers send `"delta": null` and `"tool_calls": null` for a piece without them, so null counts
/// as an absent field (local-engines.md 5).
fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// Server-sent events of one `/v1/chat/completions` answer. A chunk can end anywhere, inside a
/// character included.
#[derive(Default)]
pub struct AnswerEvents {
    framing: EventFraming,
}

#[derive(Default)]
pub(crate) struct EventFraming {
    line: Vec<u8>,
    data: Vec<u8>,
    /// The event being read has the field `event: error`.
    error_event: bool,
}

impl EventFraming {
    pub(crate) fn read(
        &mut self,
        chunk: &[u8],
        mut on_data: impl FnMut(&[u8]) -> Result<bool, ServingError>,
    ) -> Result<bool, ServingError> {
        for &byte in chunk {
            if byte != b'\n' {
                self.line.push(byte);
                if self.line.len() + self.data.len() > EVENT_LIMIT {
                    return Err(ServingError::Interrupted);
                }
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let line = line.strip_suffix(b"\r").unwrap_or(&line);
            if !line.is_empty() {
                // Comments keep the connection alive. The other fields carry nothing here.
                if let Some(data) = line.strip_prefix(b"data:") {
                    if !self.data.is_empty() {
                        self.data.push(b'\n');
                    }
                    self.data
                        .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                } else if let Some(name) = line.strip_prefix(b"event:") {
                    self.error_event = name.strip_prefix(b" ").unwrap_or(name) == b"error";
                }
                continue;
            }
            let data = std::mem::take(&mut self.data);
            // An error event interrupts the answer whatever its data carries.
            if std::mem::take(&mut self.error_event) {
                return Err(ServingError::Interrupted);
            }
            if !data.is_empty() && on_data(&data)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl AnswerEvents {
    /// True once the final `[DONE]` event has arrived. Errors: `Interrupted` for an error event,
    /// named by `event: error` or by an `error` key, an event over `EVENT_LIMIT` or an event that
    /// is not JSON.
    pub fn read(
        &mut self,
        chunk: &[u8],
        on_delta: &mut impl FnMut(AnswerDelta<'_>),
    ) -> Result<bool, ServingError> {
        self.framing.read(chunk, |data| {
            if data == b"[DONE]" {
                return Ok(true);
            }
            let event: ChatEvent =
                serde_json::from_slice(data).map_err(|_| ServingError::Interrupted)?;
            if event.error.is_some() {
                return Err(ServingError::Interrupted);
            }
            for choice in event.choices {
                let text = choice.delta.content.as_deref().unwrap_or_default();
                if !text.is_empty() {
                    on_delta(AnswerDelta::Text(text));
                }
                for call in &choice.delta.tool_calls {
                    on_delta(AnswerDelta::ToolCall(call));
                }
                if let Some(reason) = choice.finish_reason.as_deref() {
                    on_delta(AnswerDelta::Finish(reason));
                }
            }
            Ok(false)
        })
    }
}

#[cfg(test)]
mod tests;
