//! The rate table: the check of usage.md 5.11 on test tables and the shipped file, and the
//! lookup of usage.md 3.4.

use chrono::{DateTime, NaiveDate};

use super::*;
use crate::wire::usage::{UsageCurrency, UsageMicros};

const TODAY: NaiveDate = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();

fn entry(id: &str, client: AccountClient, model: &str, from: &str) -> UsageRate {
    UsageRate {
        id: id.into(),
        client,
        model: model.into(),
        from: from.into(),
        currency: UsageCurrency::Usd,
        source: "https://example.invalid/pricing".into(),
        read_on: from.into(),
        evidence: "Example Model: input $3 / MTok".into(),
        id_source: None,
        archive: None,
        archived_on: None,
        lower_bound: false,
        note: None,
        micros_per_mtok: UsageMicros {
            input: 3_000_000,
            cache_write: 3_750_000,
            cache_read: 300_000,
            output: 15_000_000,
        },
    }
}

fn file(rates: Vec<UsageRate>) -> RateFile {
    RateFile { version: 1, rates }
}

fn errors(rates: Vec<UsageRate>) -> Vec<RateError> {
    check_on(&file(rates), TODAY).expect_err("the table must be refused")
}

fn hour(text: &str) -> i64 {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .timestamp_millis()
}

#[test]
fn the_shipped_file_passes_its_check() {
    let shipped = RateFile::parse(SHIPPED).expect("rates.json passes the check");
    assert_eq!(shipped.version, 1);
    check(&shipped).unwrap();
    let (table, invalid) = RateTable::shipped();
    assert!(!invalid);
    assert!(
        table
            .lookup(AccountClient::ClaudeCode, "any-model", 0)
            .is_none()
            || !shipped.rates.is_empty()
    );
}

#[test]
fn shipped_flash_rates_change_at_the_start_of_2027() {
    let (table, invalid) = RateTable::shipped();
    assert!(!invalid);

    for model in ["gemini-3.6-flash", "gemini-3.8-flash"] {
        let rate_at = |at| table.lookup(AccountClient::Antigravity, model, hour(at));
        assert!(rate_at("2026-11-02T23:00:00Z").is_none(), "{model}");
        for at in ["2026-11-03T00:00:00Z", "2026-12-31T23:00:00Z"] {
            assert_eq!(
                rate_at(at).unwrap().micros_per_mtok,
                UsageMicros {
                    input: 750_000,
                    cache_write: 750_000,
                    cache_read: 75_000,
                    output: 3_750_000,
                },
                "{model} at {at}"
            );
        }
        assert_eq!(
            rate_at("2027-01-01T00:00:00Z").unwrap().micros_per_mtok,
            UsageMicros {
                input: 1_500_000,
                cache_write: 1_500_000,
                cache_read: 150_000,
                output: 7_500_000,
            },
            "{model}"
        );
    }
}

#[test]
fn a_valid_test_table_passes_and_an_empty_one_too() {
    check_on(&file(Vec::new()), TODAY).unwrap();
    check_on(
        &file(vec![
            entry(
                "a",
                AccountClient::ClaudeCode,
                "claude-example-1",
                "2026-12-01",
            ),
            entry(
                "b",
                AccountClient::ClaudeCode,
                "claude-example-1",
                "2026-12-10",
            ),
            entry(
                "c",
                AccountClient::Antigravity,
                "claude-example-1",
                "2026-12-01",
            ),
        ]),
        TODAY,
    )
    .unwrap();
}

#[test]
fn two_entries_with_the_same_model_and_from_are_refused() {
    let found = errors(vec![
        entry(
            "a",
            AccountClient::ClaudeCode,
            "claude-example-1",
            "2026-12-01",
        ),
        entry(
            "b",
            AccountClient::ClaudeCode,
            "claude-example-1",
            "2026-12-01",
        ),
    ]);
    assert!(found.contains(&RateError::DuplicateModelAndFrom { id: "b".into() }));
    let found = errors(vec![
        entry(
            "a",
            AccountClient::ClaudeCode,
            "claude-example-1",
            "2026-12-01",
        ),
        entry("a", AccountClient::Codex, "claude-example-2", "2026-12-01"),
    ]);
    assert!(found.contains(&RateError::DuplicateId("a".into())));
}

#[test]
fn an_entry_with_model_prefix_is_refused() {
    let text = r#"{"version": 1, "rates": [{
        "id": "a", "client": "claude_code", "model_prefix": "claude-example", "from": "2026-12-01",
        "currency": "USD", "source": "https://example.invalid/pricing", "read_on": "2026-12-12",
        "evidence": "Example", "lower_bound": false,
        "micros_per_mtok": {"input": 1, "cache_write": 1, "cache_read": 1, "output": 1}}]}"#;
    let found = RateFile::parse(text).expect_err("model_prefix is not a field");
    assert!(matches!(found.as_slice(), [RateError::Parse(_)]));
}

#[test]
fn an_archive_without_its_date_is_refused_and_so_is_a_date_without_an_archive() {
    let mut rate = entry(
        "a",
        AccountClient::ClaudeCode,
        "claude-example-1",
        "2026-12-01",
    );
    rate.archive = Some("https://archive.example.invalid/pricing".into());
    assert!(errors(vec![rate.clone()]).contains(&RateError::ArchivePair { id: "a".into() }));
    rate.archive = None;
    rate.archived_on = Some("2026-12-01".into());
    assert!(errors(vec![rate.clone()]).contains(&RateError::ArchivePair { id: "a".into() }));
    rate.archive = Some("https://archive.example.invalid/pricing".into());
    check_on(&file(vec![rate]), TODAY).unwrap();
}

#[test]
fn the_other_rules_of_the_check_each_refuse_their_entry() {
    let base = || {
        entry(
            "a",
            AccountClient::ClaudeCode,
            "claude-example-1",
            "2026-12-01",
        )
    };
    let mut http = base();
    http.source = "http://example.invalid/pricing".into();
    assert!(errors(vec![http]).contains(&RateError::NotHttps {
        id: "a".into(),
        field: "source"
    }));
    let mut bare = base();
    bare.evidence = " ".into();
    assert!(errors(vec![bare]).contains(&RateError::EmptyEvidence { id: "a".into() }));
    let mut qwen = base();
    qwen.client = AccountClient::QwenCode;
    assert!(errors(vec![qwen]).contains(&RateError::QwenCode { id: "a".into() }));
    let mut alias = base();
    alias.model = "opus".into();
    assert!(errors(vec![alias]).contains(&RateError::AliasModel { id: "a".into() }));
    let mut family = base();
    family.model = "claude-example-*".into();
    assert!(errors(vec![family]).contains(&RateError::BadModel { id: "a".into() }));
    let mut future = base();
    future.read_on = "2026-12-13".into();
    future.from = "2026-12-13".into();
    assert!(errors(vec![future]).contains(&RateError::ReadOnInFuture { id: "a".into() }));
    let mut late = base();
    late.from = "2026-12-13".into();
    assert!(errors(vec![late]).contains(&RateError::FromUnsupported { id: "a".into() }));
    let mut bound = base();
    bound.lower_bound = true;
    assert!(errors(vec![bound]).contains(&RateError::LowerBoundWithoutNote { id: "a".into() }));
    let mut id = base();
    id.id = "Upper".into();
    assert!(errors(vec![id]).contains(&RateError::BadId("Upper".into())));
    let mut date = base();
    date.from = "2026-13-01".into();
    assert!(errors(vec![date]).contains(&RateError::BadDate {
        id: "a".into(),
        field: "from"
    }));
    let wrong_version = RateFile {
        version: 2,
        rates: Vec::new(),
    };
    assert_eq!(
        check_on(&wrong_version, TODAY),
        Err(vec![RateError::Version(2)])
    );
}

#[test]
fn lookup_takes_the_latest_entry_in_force_and_prices_exact_ids_only() {
    let table = RateTable::new(file(vec![
        entry(
            "old",
            AccountClient::ClaudeCode,
            "claude-example-1",
            "2026-12-01",
        ),
        entry(
            "new",
            AccountClient::ClaudeCode,
            "claude-example-1",
            "2026-12-12",
        ),
        entry(
            "gem",
            AccountClient::Antigravity,
            "gemini-example",
            "2026-12-01",
        ),
    ]));
    let id = |client, model: &str, at: &str| {
        table
            .lookup(client, model, hour(at))
            .map(|rate| rate.id.clone())
    };
    let claude = AccountClient::ClaudeCode;
    // The latest of two entries in force, by the bucket hour's UTC date.
    assert_eq!(
        id(claude, "claude-example-1", "2026-12-11T23:00:00Z"),
        Some("old".into())
    );
    assert_eq!(
        id(claude, "claude-example-1", "2026-12-12T00:00:00Z"),
        Some("new".into())
    );
    // An entry that starts the day after the bucket does not price it.
    assert_eq!(id(claude, "claude-example-1", "2026-11-30T23:00:00Z"), None);
    // An id with no entry of its own stays unpriced beside a priced id that shares its prefix.
    assert_eq!(
        id(claude, "claude-example-1-20261201", "2026-12-12T00:00:00Z"),
        None
    );
    assert_eq!(id(claude, "claude-example", "2026-12-12T00:00:00Z"), None);
    // The client is part of the key; a bucket without a model has no price.
    assert_eq!(
        id(
            AccountClient::Codex,
            "claude-example-1",
            "2026-12-12T00:00:00Z"
        ),
        None
    );
    assert_eq!(
        id(
            AccountClient::Antigravity,
            "gemini-example",
            "2026-12-12T00:00:00Z"
        ),
        Some("gem".into())
    );
    assert_eq!(id(claude, "", "2026-12-12T00:00:00Z"), None);
}

fn unsupported(rate: &UsageRate) -> bool {
    check_on(&file(vec![rate.clone()]), TODAY)
        .err()
        .is_some_and(|found| {
            found.contains(&RateError::FromUnsupported {
                id: rate.id.clone(),
            })
        })
}

/// An entry read on 2026-12-12 whose `from`, evidence and archive the cases below vary.
fn dated(from: &str, evidence: &str, archived_on: Option<&str>) -> UsageRate {
    let mut rate = entry(
        "a",
        AccountClient::ClaudeCode,
        "claude-example-1",
        "2026-12-12",
    );
    rate.from = from.into();
    rate.evidence = evidence.into();
    if let Some(day) = archived_on {
        rate.archive = Some("https://archive.example.invalid/pricing".into());
        rate.archived_on = Some(day.into());
    }
    rate
}

#[test]
fn from_is_the_read_date_when_nothing_else_dates_the_prices() {
    let plain = "Example Model: input $3 / MTok";
    assert!(!unsupported(&dated("2026-12-12", plain, None)));
    // Backdated or dated ahead with neither a stated date nor an archive: refused.
    assert!(unsupported(&dated("2026-12-01", plain, None)));
    assert!(unsupported(&dated("2026-12-20", plain, None)));
}

#[test]
fn from_is_the_archive_date_when_there_is_an_archive_and_no_stated_date() {
    let plain = "Example Model: input $3 / MTok";
    assert!(!unsupported(&dated(
        "2026-12-01",
        plain,
        Some("2026-12-01")
    )));
    // `read_on` loses to the archive, and so does any other date.
    assert!(unsupported(&dated("2026-12-12", plain, Some("2026-12-01"))));
    assert!(unsupported(&dated("2026-11-20", plain, Some("2026-12-01"))));
}

#[test]
fn from_is_the_stated_date_and_it_beats_the_archive_and_the_read_date() {
    for quote in [
        "Input $3 / MTok, effective 2026-12-20",
        "Prices apply from December 20, 2026.",
        "As of DEC 20 2026 input costs $3",
        "Effective 20 December 2026: input $3",
        "Effective Dec. 20th, 2026: input $3",
    ] {
        assert!(!unsupported(&dated("2026-12-20", quote, None)), "{quote}");
        // With the read date as `from`, a stated date a week later is not the winner.
        assert!(unsupported(&dated("2026-12-12", quote, None)), "{quote}");
        // And the archive's date does not win over it either.
        assert!(
            unsupported(&dated("2026-12-01", quote, Some("2026-12-01"))),
            "{quote}"
        );
        assert!(
            !unsupported(&dated("2026-12-20", quote, Some("2026-12-01"))),
            "{quote}"
        );
    }
}

#[test]
fn a_stated_date_is_a_whole_date_never_a_part_of_a_longer_one() {
    // 11 December is not the 1st, and 2026-12-11 is not 2026-12-01 or 2026-12-1.
    for quote in [
        "Effective 11 December 2026: input $3",
        "Effective December 11, 2026: input $3",
        "Effective 2026-12-11: input $3",
        "Effective 2026-12-110: input $3",
    ] {
        assert!(unsupported(&dated("2026-12-01", quote, None)), "{quote}");
    }
    assert!(!unsupported(&dated(
        "2026-12-11",
        "Effective 11 December 2026: input $3",
        None
    )));
    // A month and a year alone state no day.
    assert!(unsupported(&dated(
        "2026-12-01",
        "Prices for December 2026: input $3",
        None
    )));
    assert!(!unsupported(&dated(
        "2026-12-12",
        "Prices for December 2026: input $3",
        None
    )));
}

#[test]
fn an_end_date_alone_leaves_the_archive_and_read_date_fallbacks() {
    for quote in [
        "Input $3 through December 31, 2026.",
        "UNTIL 2026-12-31 input $3",
        "Input $3 for the period ending 31 December 2026.",
    ] {
        assert!(unsupported(&dated("2026-12-31", quote, None)), "{quote}");
        assert!(!unsupported(&dated("2026-12-12", quote, None)), "{quote}");
        check_on(
            &file(vec![dated("2026-12-01", quote, Some("2026-12-01"))]),
            TODAY,
        )
        .unwrap();
        assert!(unsupported(&dated("2026-12-12", quote, Some("2026-12-01"))));
    }
}

#[test]
fn an_effective_date_wins_when_the_evidence_also_states_an_end_date() {
    let quote = "Input $5 through December 31, 2026. Input $3 starting January 1, 2027.";
    let archive = Some("2026-12-01");
    for unsupported_from in ["2026-12-31", "2026-12-12", "2026-12-01"] {
        assert!(unsupported(&dated(unsupported_from, quote, archive)));
    }
    check_on(&file(vec![dated("2027-01-01", quote, archive)]), TODAY).unwrap();
}

#[test]
fn with_two_stated_effective_dates_from_is_one_of_them() {
    let both = "From 2026-12-10 input $5; from 2026-12-15 input $3";
    assert!(!unsupported(&dated("2026-12-10", both, None)));
    assert!(!unsupported(&dated("2026-12-15", both, None)));
    assert!(unsupported(&dated("2026-12-12", both, None)));
}
