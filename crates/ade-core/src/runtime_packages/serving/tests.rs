use serde_json::json;

use super::*;

/// Reads every chunk and collects the text, the tool calls and whether `[DONE]` arrived.
fn read_all(chunks: &[&[u8]]) -> Result<(String, Vec<Value>, bool), ServingError> {
    let mut events = AnswerEvents::default();
    let mut text = String::new();
    let mut calls = Vec::new();
    let mut done = false;
    for chunk in chunks {
        done = events.read(chunk, &mut |delta| match delta {
            AnswerDelta::Text(piece) => text.push_str(piece),
            AnswerDelta::ToolCall(call) => calls.push(call.clone()),
            AnswerDelta::Finish(_) => {}
        })?;
    }
    Ok((text, calls, done))
}

#[test]
fn a_character_split_between_chunks_arrives_whole() {
    let event = "data: {\"choices\":[{\"delta\":{\"content\":\"Привет\"}}]}\n\n";
    let bytes = event.as_bytes();
    let middle = event.find("Привет").unwrap() + 1;
    let (text, calls, done) =
        read_all(&[&bytes[..middle], &bytes[middle..], b"data: [DONE]\n\n"]).unwrap();
    assert_eq!(text, "Привет");
    assert!(calls.is_empty());
    assert!(done);
}

#[test]
fn comments_and_carriage_returns_carry_nothing() {
    let chunks: [&[u8]; 3] = [
        b": keep-alive\r\n\r\n",
        b"event: message\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\r\n\r\n",
        b"data: [DONE]\r\n\r\n",
    ];
    let (text, _, done) = read_all(&chunks).unwrap();
    assert_eq!(text, "ok");
    assert!(done);
}

#[test]
fn tool_call_fragments_reach_the_engine_parser_in_order() {
    let first = json!({
        "index": 0,
        "id": "call_1",
        "type": "function",
        "function": {"name": "read_file", "arguments": ""}
    });
    let second = json!({"index": 0, "function": {"arguments": "{\"path\":\"a\"}"}});
    let events = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"tool_calls": [first]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [second]}}]}),
    );
    let (text, calls, done) = read_all(&[events.as_bytes()]).unwrap();
    assert_eq!(text, "");
    assert_eq!(calls, vec![first, second]);
    assert!(done);
}

#[test]
fn an_error_event_interrupts_the_answer() {
    let result = read_all(&[
        b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
        b"data: {\"error\":{\"message\":\"out of memory\"}}\n\n",
    ]);
    assert_eq!(result, Err(ServingError::Interrupted));
}

#[test]
fn an_error_event_without_an_error_key_interrupts_the_answer() {
    let result = read_all(&[
        b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
        b"event: error\ndata: {\"message\":\"out of memory\"}\n\n",
        b"data: [DONE]\n\n",
    ]);
    assert_eq!(result, Err(ServingError::Interrupted));
}

#[test]
fn null_delta_and_tool_calls_count_as_absent() {
    let (text, calls, done) = read_all(&[
        b"data: {\"choices\":[{\"delta\":null,\"finish_reason\":null}]}\n\n",
        b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\",\"tool_calls\":null}}]}\n\n",
        b"data: [DONE]\n\n",
    ])
    .unwrap();
    assert_eq!(text, "ok");
    assert!(calls.is_empty());
    assert!(done);
}

#[test]
fn the_finish_reason_reaches_the_caller_after_the_text() {
    let mut events = AnswerEvents::default();
    let mut pieces = Vec::new();
    let done = events
        .read(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"cut\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
            &mut |delta| match delta {
                AnswerDelta::Text(piece) => pieces.push(format!("text:{piece}")),
                AnswerDelta::ToolCall(_) => pieces.push("tool_call".to_owned()),
                AnswerDelta::Finish(reason) => pieces.push(format!("finish:{reason}")),
            },
        )
        .unwrap();
    assert_eq!(pieces, ["text:cut", "finish:length"]);
    assert!(done);
}

#[test]
fn an_event_over_the_limit_interrupts_the_answer() {
    let mut event = b"data: ".to_vec();
    event.resize(EVENT_LIMIT + 1, b'a');
    assert_eq!(read_all(&[&event]), Err(ServingError::Interrupted));
}

#[test]
fn an_event_that_is_not_json_interrupts_the_answer() {
    assert_eq!(
        read_all(&[b"data: {not json\n\n"]),
        Err(ServingError::Interrupted)
    );
}

#[test]
fn a_stream_without_its_final_event_is_not_done() {
    let (text, _, done) =
        read_all(&[b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n"]).unwrap();
    assert_eq!(text, "partial");
    assert!(!done);
}
