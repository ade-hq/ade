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

#[test]
fn from_is_the_stated_effective_date_else_the_archive_date_else_read_on() {
    let base = || {
        entry(
            "a",
            AccountClient::ClaudeCode,
            "claude-example-1",
            "2026-12-12",
        )
    };
    // Backdated with neither a stated effective date nor an archive: refused.
    let mut backdated = base();
    backdated.from = "2026-12-01".into();
    assert!(
        errors(vec![backdated.clone()]).contains(&RateError::FromUnsupported { id: "a".into() })
    );
    // The page states the date: ISO or in words, in any case.
    for quote in [
        "Input $3 / MTok, effective 2026-12-01",
        "Prices apply from December 1, 2026.",
        "As of DEC 1 2026 input costs $3",
        "Effective 1 December 2026: input $3",
    ] {
        backdated.evidence = quote.into();
        check_on(&file(vec![backdated.clone()]), TODAY)
            .unwrap_or_else(|found| panic!("{quote}: {found:?}"));
    }
    // A different date in the evidence does not support this `from`.
    backdated.evidence = "Effective 2026-12-02: input $3".into();
    assert!(
        errors(vec![backdated.clone()]).contains(&RateError::FromUnsupported { id: "a".into() })
    );
    // The earliest capture's date supports it, when the archive comes with it.
    backdated.evidence = "Example Model: input $3 / MTok".into();
    backdated.archive = Some("https://archive.example.invalid/pricing".into());
    backdated.archived_on = Some("2026-12-01".into());
    check_on(&file(vec![backdated.clone()]), TODAY).unwrap();
    // But not a date that is neither the capture's nor stated.
    backdated.from = "2026-11-20".into();
    assert!(errors(vec![backdated]).contains(&RateError::FromUnsupported { id: "a".into() }));
    // A future effective date that the page states is allowed on a page read before it.
    let mut future = base();
    future.from = "2026-12-20".into();
    assert!(errors(vec![future.clone()]).contains(&RateError::FromUnsupported { id: "a".into() }));
    future.evidence = "New prices take effect on December 20, 2026: input $3".into();
    check_on(&file(vec![future]), TODAY).unwrap();
    // `from` equal to `read_on` needs nothing.
    check_on(&file(vec![base()]), TODAY).unwrap();
}
