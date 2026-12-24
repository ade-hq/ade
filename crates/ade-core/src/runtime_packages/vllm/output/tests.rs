use serde_json::json;

use super::*;

const TOOL_CALLS: &[u8] = include_bytes!("../../../../tests/fixtures/vllm/answer-tool-calls.sse");
const CUT: &[u8] = include_bytes!("../../../../tests/fixtures/vllm/answer-cut.sse");

/// Reads a stream in chunks of `size` bytes, so pieces and characters split anywhere.
fn read(stream: &[u8], size: usize) -> Result<Answer, ServingError> {
    let mut events = AnswerEvents::default();
    let mut builder = AnswerBuilder::default();
    let mut done = false;
    for chunk in stream.chunks(size) {
        done = builder.read(&mut events, chunk)?;
    }
    assert!(done, "the stream ends with [DONE]");
    builder.finish()
}

fn build(pieces: &[Value], finish: &str) -> Result<Answer, ServingError> {
    let mut builder = AnswerBuilder::default();
    for piece in pieces {
        builder.push(AnswerDelta::ToolCall(piece))?;
    }
    builder.push(AnswerDelta::Finish(finish))?;
    builder.finish()
}

#[test]
fn text_and_streamed_tool_calls_build_one_complete_answer() {
    for size in [1, 7, TOOL_CALLS.len()] {
        let answer = read(TOOL_CALLS, size).unwrap();
        assert_eq!(answer.text, "Checking the weather.");
        assert_eq!(answer.end, AnswerEnd::Complete);
        assert_eq!(
            answer.tool_calls,
            [
                ToolCall {
                    id: "chatcmpl-tool-0".into(),
                    name: "get_weather".into(),
                    arguments: r#"{"city": "Yerevan"}"#.into(),
                },
                ToolCall {
                    id: "chatcmpl-tool-1".into(),
                    name: "get_time".into(),
                    arguments: "{}".into(),
                },
            ]
        );
    }
}

#[test]
fn an_answer_cut_by_the_token_limit_is_never_complete() {
    let answer = read(CUT, 5).unwrap();
    assert_eq!(answer.end, AnswerEnd::Cut);
    assert_eq!(answer.text, "The first");
    // The unfinished arguments stay as they came; nobody runs a cut call.
    assert_eq!(answer.tool_calls[0].arguments, r#"{"city": "Yer"#);
}

#[test]
fn an_answer_without_a_known_finish_reason_is_interrupted() {
    assert_eq!(
        AnswerBuilder::default().finish(),
        Err(ServingError::Interrupted)
    );
    assert_eq!(build(&[], "abort"), Err(ServingError::Interrupted));
}

#[test]
fn a_call_without_arguments_gets_an_empty_object() {
    let answer = build(
        &[json!({"index": 0, "id": "call-0", "function": {"name": "list"}})],
        "tool_calls",
    )
    .unwrap();
    assert_eq!(answer.tool_calls[0].arguments, "{}");
}

#[test]
fn malformed_tool_call_pieces_are_request_errors() {
    let open = json!({"index": 0, "id": "call-0", "function": {"name": "get_weather"}});
    let cases = [
        // An index that skips a call.
        vec![json!({"index": 1, "id": "call-1", "function": {"name": "get_time"}})],
        // A first piece without its id or name.
        vec![json!({"index": 0, "function": {"name": "get_weather"}})],
        vec![json!({"index": 0, "id": "call-0", "function": {"arguments": "{}"}})],
        // A later piece that renames the call.
        vec![
            open.clone(),
            json!({"index": 0, "function": {"name": "get_time"}}),
        ],
        // A piece without an index.
        vec![json!({"id": "call-0", "function": {"name": "get_weather"}})],
    ];
    for pieces in cases {
        assert_eq!(
            build(&pieces, "tool_calls"),
            Err(ServingError::Request),
            "{pieces:?}"
        );
    }
    // Complete arguments that are not a JSON object.
    let text = json!({"index": 0, "function": {"arguments": "[1"}});
    assert_eq!(
        build(&[open, text], "tool_calls"),
        Err(ServingError::Request)
    );
}

#[test]
fn a_piece_after_the_finish_reason_is_a_request_error() {
    let mut builder = AnswerBuilder::default();
    builder.push(AnswerDelta::Finish("stop")).unwrap();
    assert_eq!(
        builder.push(AnswerDelta::Text("more")),
        Err(ServingError::Request)
    );
}
