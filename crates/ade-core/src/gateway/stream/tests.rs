use serde_json::{Value, json};

use super::{CacheLifetime, Provider, RegionalPrice, Usage, UsageIssue};

const ANTHROPIC_MODEL: &str = "claude-test";
const OPENAI_MODEL: &str = "gpt-test";
const OPENAI_DATED: &str = "gpt-test-2026-01-01";

fn anthropic() -> Usage {
    Usage::new(
        Provider::Anthropic,
        ANTHROPIC_MODEL,
        None,
        CacheLifetime::Short,
        RegionalPrice::Available,
    )
}

fn openai(cache_lifetime: CacheLifetime) -> Usage {
    Usage::new(
        Provider::OpenAi,
        OPENAI_MODEL,
        Some(OPENAI_DATED),
        cache_lifetime,
        RegionalPrice::None,
    )
}

fn event(usage: &mut Usage, data: Value) {
    usage.push(format!("data: {data}\n\n").as_bytes());
}

fn anthropic_answer(start: Value, delta: Value) -> Usage {
    let mut usage = anthropic();
    event(
        &mut usage,
        json!({"type": "message_start", "message": {
            "model": ANTHROPIC_MODEL, "usage": start
        }}),
    );
    event(&mut usage, json!({"type": "message_delta", "usage": delta}));
    event(&mut usage, json!({"type": "message_stop"}));
    usage
}

fn openai_answer(mut usage: Usage, model: &str, fields: Value) -> Usage {
    let mut response = fields.as_object().unwrap().clone();
    response.insert("model".to_owned(), json!(model));
    event(
        &mut usage,
        json!({"type": "response.completed", "response": response}),
    );
    usage
}

#[test]
fn anthropic_settles_only_at_stop_and_uses_the_final_cumulative_usage() {
    let mut usage = anthropic();
    usage.push(concat!(
        "event: message_start\r\n",
        "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-test\",\"usage\":{\"input_tokens\":3000,",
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
    let mut usage = openai(CacheLifetime::Short);
    usage.push(concat!(
        ": keepalive\n\n",
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"model\":\"gpt-test\",\"usage\":{\"input_tokens\":6000,",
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
    let mut open_ai = openai(CacheLifetime::Short);
    open_ai.push(concat!(
        "data: {\"type\":\"response.in_progress\",\"response\":{\"model\":\"gpt-test\",\"usage\":{\"input_tokens\":6000,\"output_tokens\":9}}}\n\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"model\":\"gpt-test\",\"usage\":null}}\n\n",
    ).as_bytes());
    assert!(open_ai.final_tokens().is_none());
    let mut anthropic = anthropic();
    anthropic.push(concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-test\",\"usage\":{\"input_tokens\":3000,\"output_tokens\":1}}}\n\n",
        "data: {\"type\":\"error\"}\n\n",
    ).as_bytes());
    assert!(anthropic.final_tokens().is_none());
}

#[test]
fn anthropic_null_cache_counts_and_delta_input_use_the_existing_totals() {
    let usage = anthropic_answer(
        json!({"input_tokens": 100, "cache_creation_input_tokens": null, "cache_read_input_tokens": null}),
        json!({"input_tokens": null, "cache_creation_input_tokens": null, "cache_read_input_tokens": null, "output_tokens": 5}),
    );
    let tokens = usage.final_tokens().expect("nullable fields must settle");
    assert_eq!(
        (
            tokens.input_tokens,
            tokens.cache_write_tokens,
            tokens.cache_read_tokens,
            tokens.output_tokens
        ),
        (100, 0, 0, 5)
    );
}

#[test]
fn openai_null_cache_details_do_not_drop_final_usage() {
    let usage = openai_answer(
        openai(CacheLifetime::Short),
        OPENAI_MODEL,
        json!({"usage": {
            "input_tokens": 100, "output_tokens": 5,
            "input_tokens_details": {"cached_tokens": null, "cache_write_tokens": null, "cache_write_tokens_details": null},
            "output_tokens_details": null
        }}),
    );
    let tokens = usage.final_tokens().expect("nullable details must settle");
    assert_eq!(
        (
            tokens.input_tokens,
            tokens.cache_write_tokens,
            tokens.cache_read_tokens,
            tokens.output_tokens
        ),
        (100, 0, 0, 5)
    );
}

#[test]
fn anthropic_keeps_the_two_cache_write_lifetimes_and_uses_long_for_unknown_writes() {
    let usage = anthropic_answer(
        json!({"input_tokens": 100, "cache_creation_input_tokens": 80, "cache_creation": {
            "ephemeral_5m_input_tokens": 30, "ephemeral_1h_input_tokens": 50
        }}),
        json!({"output_tokens": 5, "cache_creation_input_tokens": 100}),
    );
    assert_eq!(usage.cache_writes(), Some((30, 70)));

    let unknown = anthropic_answer(
        json!({"input_tokens": 100, "cache_creation_input_tokens": 80}),
        json!({"output_tokens": 5}),
    );
    assert_eq!(unknown.cache_writes(), Some((0, 80)));

    let inconsistent = anthropic_answer(
        json!({"input_tokens": 100, "cache_creation_input_tokens": 80, "cache_creation": {
            "ephemeral_5m_input_tokens": 31, "ephemeral_1h_input_tokens": 50
        }}),
        json!({"output_tokens": 5}),
    );
    assert_eq!(inconsistent.issue(), Some(UsageIssue::CacheBreakdown));
}

#[test]
fn openai_keeps_reported_cache_write_lifetimes_or_uses_the_admitted_lifetime() {
    let split = openai_answer(
        openai(CacheLifetime::Short),
        OPENAI_MODEL,
        json!({"usage": {
            "input_tokens": 100, "output_tokens": 5, "input_tokens_details": {
                "cached_tokens": 10, "cache_write_tokens": 70, "cache_write_tokens_details": {
                    "ttl_30m_tokens": 30, "ttl_12h_tokens": 40
                }
            }
        }}),
    );
    assert_eq!(split.cache_writes(), Some((30, 40)));
    assert_eq!(split.final_tokens().unwrap().input_tokens, 20);

    for (lifetime, expected) in [
        (CacheLifetime::Short, (70, 0)),
        (CacheLifetime::Long, (0, 70)),
    ] {
        let unspecified = openai_answer(
            openai(lifetime),
            OPENAI_MODEL,
            json!({"usage": {
                "input_tokens": 100, "output_tokens": 5, "input_tokens_details": {"cache_write_tokens": 70}
            }}),
        );
        assert_eq!(unspecified.cache_writes(), Some(expected));
    }
}

#[test]
fn unsupported_anthropic_usage_keeps_the_hold_with_its_reason() {
    for (extra, reason) in [
        (
            json!({"server_tool_use": {"web_search_requests": 1}}),
            UsageIssue::ServerTool,
        ),
        (json!({"service_tier": "priority"}), UsageIssue::ServiceTier),
        (json!({"speed": "fast"}), UsageIssue::Speed),
        (json!({"inference_geo": "us"}), UsageIssue::Region),
        (
            json!({"iterations": [{"type": "message"}, {"type": "message"}]}),
            UsageIssue::Iterations,
        ),
    ] {
        let mut delta = extra.as_object().unwrap().clone();
        delta.insert("output_tokens".to_owned(), json!(5));
        let usage = anthropic_answer(json!({"input_tokens": 100}), Value::Object(delta));
        assert_eq!(usage.issue(), Some(reason));
        assert!(usage.final_tokens().is_none());
    }
    let standard = anthropic_answer(
        json!({"input_tokens": 100, "service_tier": "standard", "speed": "standard", "inference_geo": "global"}),
        json!({"output_tokens": 5, "server_tool_use": {"web_fetch_requests": 0, "web_search_requests": 0},
            "iterations": [{"type": "message", "model": ANTHROPIC_MODEL}]}),
    );
    assert!(standard.final_tokens().is_some());
}

#[test]
fn unsupported_openai_usage_keeps_the_hold_with_its_reason() {
    for (extra, reason) in [
        (json!({"service_tier": "priority"}), UsageIssue::ServiceTier),
        (
            json!({"output": [{"type": "web_search_call", "status": "completed"}]}),
            UsageIssue::ServerTool,
        ),
    ] {
        let mut response = extra.as_object().unwrap().clone();
        response.insert(
            "usage".to_owned(),
            json!({"input_tokens": 100, "output_tokens": 5}),
        );
        let usage = openai_answer(
            openai(CacheLifetime::Short),
            OPENAI_MODEL,
            Value::Object(response),
        );
        assert_eq!(usage.issue(), Some(reason));
        assert!(usage.final_tokens().is_none());
    }
}

#[test]
fn provider_model_must_match_the_rate_or_its_explicit_dated_name() {
    for (model, settles) in [
        (OPENAI_MODEL, true),
        (OPENAI_DATED, true),
        ("gpt-test-2026-01-02", false),
    ] {
        let usage = openai_answer(
            openai(CacheLifetime::Short),
            model,
            json!({"usage": {
                "input_tokens": 100, "output_tokens": 5
            }}),
        );
        assert_eq!(usage.final_tokens().is_some(), settles, "{model}");
        assert_eq!(usage.issue(), (!settles).then_some(UsageIssue::Model));
    }

    let mut usage = anthropic();
    event(
        &mut usage,
        json!({"type": "message_start", "message": {
            "model": "claude-other", "usage": {"input_tokens": 100}
        }}),
    );
    event(
        &mut usage,
        json!({"type": "message_delta", "usage": {"output_tokens": 5}}),
    );
    event(&mut usage, json!({"type": "message_stop"}));
    assert_eq!(usage.issue(), Some(UsageIssue::Model));
    assert!(usage.final_tokens().is_none());
}

#[test]
fn each_anthropic_cumulative_count_keeps_its_highest_value() {
    let mut usage = anthropic();
    event(
        &mut usage,
        json!({"type": "message_start", "message": {
            "model": ANTHROPIC_MODEL,
            "usage": {"input_tokens": 100, "cache_creation_input_tokens": 30, "cache_read_input_tokens": 10, "output_tokens": 0}
        }}),
    );
    event(
        &mut usage,
        json!({"type": "message_delta", "usage": {
            "input_tokens": 200, "cache_creation_input_tokens": 60, "cache_read_input_tokens": 20, "output_tokens": 50
        }}),
    );
    event(
        &mut usage,
        json!({"type": "message_delta", "usage": {
            "input_tokens": 150, "cache_creation_input_tokens": 50, "cache_read_input_tokens": 15, "output_tokens": 45
        }}),
    );
    event(&mut usage, json!({"type": "message_stop"}));
    let tokens = usage
        .final_tokens()
        .expect("a lower snapshot cannot erase the previous usage");
    assert_eq!(
        (
            tokens.input_tokens,
            tokens.cache_write_tokens,
            tokens.cache_read_tokens,
            tokens.output_tokens
        ),
        (200, 60, 20, 50)
    );
}

#[test]
fn null_required_final_counts_never_zero_the_hold() {
    let anthropic = anthropic_answer(json!({"input_tokens": 100}), json!({"output_tokens": null}));
    assert!(anthropic.final_tokens().is_none());

    let openai = openai_answer(
        openai(CacheLifetime::Short),
        OPENAI_MODEL,
        json!({"usage": {
            "input_tokens": null, "output_tokens": 5
        }}),
    );
    assert!(openai.final_tokens().is_none());
}

#[test]
fn anthropic_fallback_block_cannot_settle_as_the_starting_model() {
    let mut usage = anthropic();
    event(
        &mut usage,
        json!({"type": "message_start", "message": {
            "model": ANTHROPIC_MODEL, "usage": {"input_tokens": 100}
        }}),
    );
    event(
        &mut usage,
        json!({"type": "content_block_start", "index": 0, "content_block": {
            "type": "fallback", "from": {"model": ANTHROPIC_MODEL}, "to": {"model": "claude-other"}
        }}),
    );
    event(
        &mut usage,
        json!({"type": "message_delta", "usage": {"output_tokens": 5}}),
    );
    event(&mut usage, json!({"type": "message_stop"}));
    assert_eq!(usage.issue(), Some(UsageIssue::Model));
    assert!(usage.final_tokens().is_none());
}

#[test]
fn cache_writes_are_priced_separately_and_rounded_once() {
    use crate::wire::usage::UsageMicros;

    let usage = anthropic_answer(
        json!({"input_tokens": 3000, "cache_creation_input_tokens": 5000, "cache_creation": {
            "ephemeral_5m_input_tokens": 4000, "ephemeral_1h_input_tokens": 1000
        }}),
        json!({"output_tokens": 30000}),
    );
    let rates = UsageMicros {
        input: 4_000_000,
        output: 20_000_000,
        cache_read: 400_000,
        cache_write: 8_000_000,
    };
    // 3000 × $4/M + 30000 × $20/M + 4000 × $5/M + 1000 × $8/M rounds up to 64¢.
    assert_eq!(usage.charge_cents(&rates, 5_000_000).unwrap().unwrap(), 64);
}

#[test]
fn region_sentinel_settles_only_without_a_regional_price() {
    for (regional_price, geo, expected) in [
        (RegionalPrice::None, "not_available", None),
        (
            RegionalPrice::Available,
            "not_available",
            Some(UsageIssue::Region),
        ),
        (RegionalPrice::Available, "global", None),
        (RegionalPrice::Available, "us", Some(UsageIssue::Region)),
        (RegionalPrice::None, "us", Some(UsageIssue::Region)),
    ] {
        let mut usage = Usage::new(
            Provider::Anthropic,
            ANTHROPIC_MODEL,
            None,
            CacheLifetime::Short,
            regional_price,
        );
        event(
            &mut usage,
            json!({"type": "message_start", "message": {
                "model": ANTHROPIC_MODEL, "usage": {"input_tokens": 100, "inference_geo": geo}
            }}),
        );
        event(
            &mut usage,
            json!({"type": "message_delta", "usage": {"output_tokens": 5}}),
        );
        event(&mut usage, json!({"type": "message_stop"}));
        assert_eq!(usage.issue(), expected, "{geo}");
        assert_eq!(usage.final_tokens().is_some(), expected.is_none(), "{geo}");
    }
}
