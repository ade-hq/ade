//! Builds one vLLM answer from the pieces of the shared answer reader: the text, the tool calls
//! that vLLM's tool parser streams in `delta.tool_calls`, and how the answer ended
//! (local-engines.md 5).

use serde::Deserialize;
use serde_json::Value;

use crate::runtime_packages::serving::{AnswerDelta, AnswerEvents, ServingError};

/// One finished tool call. `arguments` is the JSON text the model produced, as in the OpenAI
/// chat format.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// How an answer ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnswerEnd {
    Complete,
    /// The token limit cut the answer (`finish_reason: length`). It is never complete, and its
    /// tool arguments can be unfinished JSON.
    Cut,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Answer {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub end: AnswerEnd,
}

/// One element of `delta.tool_calls`. The first piece of a call carries its id and function
/// name; later pieces carry the same index and more of the arguments.
#[derive(Deserialize)]
struct ToolCallPiece {
    index: usize,
    id: Option<String>,
    function: Option<FunctionPiece>,
}

#[derive(Deserialize)]
struct FunctionPiece {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Default)]
pub struct AnswerBuilder {
    text: String,
    tool_calls: Vec<ToolCall>,
    finish: Option<String>,
}

impl AnswerBuilder {
    /// Reads one chunk of the stream through the shared reader and adds its pieces. True once
    /// `[DONE]` has arrived. Errors: those of `AnswerEvents::read` and of `push`.
    pub fn read(&mut self, events: &mut AnswerEvents, chunk: &[u8]) -> Result<bool, ServingError> {
        let mut failure = None;
        let done = events.read(chunk, &mut |delta| {
            if failure.is_none() {
                failure = self.push(delta).err();
            }
        })?;
        failure.map_or(Ok(done), Err)
    }

    /// Adds the next piece. Errors: `Request` for a piece after the finish reason, a tool-call
    /// piece that skips an index, opens a call without its id and name, or renames a call.
    pub fn push(&mut self, delta: AnswerDelta<'_>) -> Result<(), ServingError> {
        if self.finish.is_some() {
            return Err(ServingError::Request);
        }
        match delta {
            AnswerDelta::Text(text) => self.text.push_str(text),
            AnswerDelta::ToolCall(piece) => self.push_tool_call(piece)?,
            AnswerDelta::Finish(reason) => self.finish = Some(reason.to_owned()),
        }
        Ok(())
    }

    fn push_tool_call(&mut self, piece: &Value) -> Result<(), ServingError> {
        let piece = ToolCallPiece::deserialize(piece).map_err(|_| ServingError::Request)?;
        let (name, arguments) = piece
            .function
            .map_or((None, None), |function| (function.name, function.arguments));
        if piece.index == self.tool_calls.len() {
            let (Some(id), Some(name)) = (piece.id, name) else {
                return Err(ServingError::Request);
            };
            if id.is_empty() || name.is_empty() {
                return Err(ServingError::Request);
            }
            self.tool_calls.push(ToolCall {
                id,
                name,
                arguments: arguments.unwrap_or_default(),
            });
            return Ok(());
        }
        let call = self
            .tool_calls
            .get_mut(piece.index)
            .ok_or(ServingError::Request)?;
        if piece.id.is_some_and(|id| id != call.id) || name.is_some_and(|name| name != call.name) {
            return Err(ServingError::Request);
        }
        call.arguments.push_str(&arguments.unwrap_or_default());
        Ok(())
    }

    /// The answer, once the reader has seen `[DONE]`. Errors: `Interrupted` without a finish
    /// reason or with one other than `stop`, `tool_calls` or `length`; `Request` for a complete
    /// answer whose tool arguments are not a JSON object.
    pub fn finish(self) -> Result<Answer, ServingError> {
        let end = match self.finish.as_deref() {
            Some("stop" | "tool_calls") => AnswerEnd::Complete,
            Some("length") => AnswerEnd::Cut,
            _ => return Err(ServingError::Interrupted),
        };
        let mut tool_calls = self.tool_calls;
        if end == AnswerEnd::Complete {
            for call in &mut tool_calls {
                // A call without parameters can stream no argument text at all.
                if call.arguments.is_empty() {
                    call.arguments.push_str("{}");
                }
                let arguments: Value =
                    serde_json::from_str(&call.arguments).map_err(|_| ServingError::Request)?;
                if !arguments.is_object() {
                    return Err(ServingError::Request);
                }
            }
        }
        Ok(Answer {
            text: self.text,
            tool_calls,
            end,
        })
    }
}

#[cfg(test)]
mod tests;
