use super::pending::{Provider, Usage};

#[test]
fn anthropic_settles_only_at_stop_and_uses_the_final_cumulative_usage() {
    let mut usage = Usage::new(Provider::Anthropic);
    usage.push(concat!(
        "event: message_start\r\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":3000,",
        "\"cache_creation_input_tokens\":120,\"cache_read_input_tokens\":50,\"output_tokens\":1}}}\r\n\r\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":10000}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":30000}}\n\n",
    ).as_bytes());
    assert!(
        usage.final_tokens().is_none(),
        "the hold must stay until message_stop"
    );
    usage.push(b"event: message_stop\r\ndata: {\"type\":\"message_stop\"}\r\n\r");
    assert!(
        usage.final_tokens().is_none(),
        "a split frame must stay open"
    );
    usage.push(b"\n");
    let tokens = usage
        .final_tokens()
        .expect("a complete Messages stream must settle");
    assert_eq!(tokens.input_tokens, 3000);
    assert_eq!(tokens.cache_write_tokens, 120);
    assert_eq!(tokens.cache_read_tokens, 50);
    assert_eq!(tokens.output_tokens, 30000);
}

#[test]
fn openai_settles_an_incomplete_response_without_counting_reasoning_twice() {
    let mut usage = Usage::new(Provider::OpenAi);
    usage.push(concat!(
        ": keepalive\n\n",
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"usage\":{\"input_tokens\":6000,",
        "\"input_tokens_details\":{\"cached_tokens\":2000,\"cache_write_tokens\":1000},",
        "\"output_tokens\":64000,\"output_tokens_details\":{\"reasoning_tokens\":63000}}}}\n\n",
    ).as_bytes());
    let tokens = usage
        .final_tokens()
        .expect("incomplete with final provider usage is billable");
    assert_eq!(tokens.input_tokens, 3000);
    assert_eq!(tokens.cache_read_tokens, 2000);
    assert_eq!(tokens.cache_write_tokens, 1000);
    assert_eq!(tokens.output_tokens, 64000);
}

#[test]
fn lost_or_invalid_final_usage_keeps_the_reservation_unresolved() {
    let mut open_ai = Usage::new(Provider::OpenAi);
    open_ai.push(concat!(
        "data: {\"type\":\"response.in_progress\",\"response\":{\"usage\":{\"input_tokens\":6000,\"output_tokens\":9}}}\n\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"usage\":null}}\n\n",
    ).as_bytes());
    assert!(open_ai.final_tokens().is_none());
    let mut anthropic = Usage::new(Provider::Anthropic);
    anthropic.push(concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":3000,\"output_tokens\":1}}}\n\n",
        "data: {\"type\":\"error\"}\n\n",
    ).as_bytes());
    assert!(anthropic.final_tokens().is_none());
}
