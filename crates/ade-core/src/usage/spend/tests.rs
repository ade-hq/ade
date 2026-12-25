//! `usage.spend` and `usage.models` over a seeded ledger, counted by hand.

use super::*;
use crate::usage::fixture::{BucketSpec, Fixture, rate, table};
use crate::wire::{
    accounts::AccountClient::{self, ClaudeCode, Codex},
    usage::{UsageEquivalentState as Priced, UsageSpendFilter},
};

const HOUR: i64 = HOUR_MS;
/// 2027-01-15 08:00 UTC, an hour boundary.
const BASE: i64 = 1_800_000_000_000;
const AS_OF: i64 = BASE + 20 * 60_000;
/// The 24 h period is [BASE - 23 h, BASE + 1 h).
const FROM: i64 = BASE - 23 * HOUR;
const TO: i64 = BASE + HOUR;

fn put(
    fixture: &Fixture,
    (project, role, account): (&'static str, &'static str, Option<&'static str>),
    (model, session, hour): (&'static str, &'static str, i64),
    tokens: [u64; 4],
) {
    fixture.bucket(BucketSpec {
        session,
        ..BucketSpec::new(project, role, account, model, hour, tokens)
    });
}

fn args(by: UsageDimension, period: UsagePeriod) -> UsageSpendArgs {
    UsageSpendArgs {
        period,
        by,
        filter: None,
        limit: None,
        matrix: None,
        task_kinds: None,
    }
}

fn filtered(by: UsageDimension, filter: UsageSpendFilter) -> UsageSpendArgs {
    UsageSpendArgs {
        filter: Some(filter),
        ..args(by, UsagePeriod::Day)
    }
}

fn run(fixture: &Fixture, table: &RateTable, args: &UsageSpendArgs) -> UsageSpendResult {
    fixture
        .with(|store| spend(store, table, args, AS_OF))
        .unwrap_or_else(|_| panic!("usage.spend failed"))
}

fn empty_table() -> RateTable {
    table(Vec::new())
}

fn base() -> Fixture {
    let fixture = Fixture::new();
    fixture.project("p1", 10, false);
    fixture.project("p2", 20, false);
    for (id, created) in [("a1", 1), ("a2", 2)] {
        fixture.account(crate::usage::fixture::AccountSpec::new(
            id, ClaudeCode, created,
        ));
    }
    for (id, project, key) in [
        ("r1", "p1", "dev"),
        ("r2", "p1", "review"),
        ("r3", "p2", "dev"),
    ] {
        fixture.role(id, project, key, key, false);
    }
    // In the period, with their input, cache read, cache write and output tokens.
    put(
        &fixture,
        ("p1", "r1", Some("a1")),
        ("m1", "s1", FROM),
        [100, 10, 20, 50],
    );
    put(
        &fixture,
        ("p1", "r1", Some("a1")),
        ("m1", "s1", BASE - 2 * HOUR),
        [200, 0, 0, 100],
    );
    put(
        &fixture,
        ("p1", "r2", Some("a2")),
        ("m2", "s2", BASE),
        [300, 0, 0, 150],
    );
    put(
        &fixture,
        ("p2", "r3", None),
        ("m1", "s3", BASE - HOUR),
        [50, 0, 0, 25],
    );
    put(
        &fixture,
        ("p2", "r3", Some("a1")),
        ("", "s4", BASE - HOUR),
        [10, 0, 0, 5],
    );
    // The first hour of the next period, and the hour before this one.
    put(
        &fixture,
        ("p1", "r1", Some("a1")),
        ("m1", "s5", TO),
        [999, 999, 999, 999],
    );
    put(
        &fixture,
        ("p1", "r1", Some("a1")),
        ("m1", "s6", FROM - HOUR),
        [999, 999, 999, 999],
    );
    fixture
}

fn tokens(input: u64, cache_read: u64, cache_write: u64, output: u64) -> AdapterTokens {
    AdapterTokens {
        input_tokens: input,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        output_tokens: output,
        reasoning_tokens: None,
    }
}

fn counts(row: &UsageSpendRow) -> (AdapterTokens, u64, u64) {
    (
        row.totals.tokens.clone(),
        row.totals.counted_tokens,
        row.totals.sessions,
    )
}

#[test]
fn confirmed_local_usage_stays_out_of_price_totals_and_the_account_matrix() {
    let fixture = Fixture::new();
    let client = AccountClient::OpenCode2;
    fixture.project("p1", 10, false);
    fixture.role("r1", "p1", "dev", "Dev", false);
    fixture.account(crate::usage::fixture::AccountSpec::new("a1", client, 1));
    // The same exact model appears with a known local engine and with unknown location.
    // Its test rate must apply only to the latter. An unlisted model is also deliberately local.
    for (session, model, engine, account, tokens) in [
        ("s1", "fixture/shared", None, Some("a1"), [11, 1, 0, 5]),
        ("s2", "fixture/shared", Some("Ollama"), None, [62, 10, 4, 8]),
        (
            "s3",
            "fixture/mini",
            Some("Ollama Fork"),
            None,
            [21, 2, 0, 9],
        ),
    ] {
        fixture.bucket(BucketSpec {
            client,
            session,
            ..BucketSpec::new("p1", "r1", account, model, BASE, tokens)
        });
        fixture.with(|store| {
            store
                .connection()
                .execute(
                    "UPDATE usage_buckets SET local_engine = ?1 WHERE session_id = ?2",
                    rusqlite::params![engine, session],
                )
                .unwrap();
        });
    }
    let rates = table(vec![rate(
        "shared-list-price",
        client,
        "fixture/shared",
        "2026-01-01",
        [1_000_000; 4],
        false,
    )]);
    let request = UsageSpendArgs {
        matrix: Some(true),
        ..args(UsageDimension::Project, UsagePeriod::Day)
    };
    let spend = run(&fixture, &rates, &request);
    assert_eq!(spend.total.counted_tokens, 16);
    assert_eq!(spend.total.equivalent.state, Priced::Priced);
    assert_eq!(spend.total.equivalent.amount_micros, 17);
    assert_eq!(spend.total.equivalent.unpriced_tokens, 0);
    assert_eq!(spend.rows[0].totals, spend.total);
    assert!(spend.unallocated.is_empty());
    let matrix = spend.matrix.unwrap();
    assert_eq!(matrix.columns.len(), 1);
    assert_eq!(matrix.columns[0].amount.counted_tokens, 16);

    let [local, fork] = spend.local.as_slice() else {
        panic!("expected two local engine/model pairs");
    };
    assert_eq!(
        (local.engine.as_str(), local.model.as_str()),
        ("Ollama", "fixture/shared")
    );
    assert_eq!(local.tokens, tokens(62, 10, 4, 8));
    assert_eq!(local.counted_tokens, 74);
    assert_eq!(local.sessions, 1);
    assert_eq!(
        (fork.engine.as_str(), fork.model.as_str()),
        ("Ollama Fork", "fixture/mini")
    );
    assert_eq!(fork.counted_tokens, 30);
    let local_wire = serde_json::to_value(local).unwrap();
    assert!(local_wire.get("equivalent").is_none());
    assert!(local_wire.get("charges").is_none());

    let models = fixture.with(|store| {
        models(
            store,
            &rates,
            &UsageModelsArgs {
                period: UsagePeriod::Day,
                filter: None,
            },
            AS_OF,
        )
        .unwrap()
    });
    assert_eq!(models.local, spend.local);
    assert_eq!(models.models.len(), 1);
    assert_eq!(models.models[0].measures.counted_tokens, 16);
    assert_eq!(models.models[0].measures.equivalent, spend.total.equivalent);
}

#[test]
fn totals_and_rows_equal_a_hand_count_and_a_bucket_at_from_counts_but_not_at_to() {
    let fixture = base();
    let result = run(
        &fixture,
        &empty_table(),
        &args(UsageDimension::Project, UsagePeriod::Day),
    );
    assert_eq!((result.from, result.to), (timestamp(FROM), timestamp(TO)));
    assert_eq!(result.as_of, timestamp(AS_OF));
    // The bucket at FROM counts, the one at TO and the one before FROM do not.
    assert_eq!(
        counts(&UsageSpendRow {
            key: UsageSpendKey::Rest { rows: 0 },
            totals: result.total.clone(),
            rate_ids: Vec::new(),
            charges: None,
        }),
        (tokens(660, 10, 20, 330), 1010, 4)
    );
    assert_eq!(result.rows.len(), 2);
    let [first, second] = &result.rows[..] else {
        panic!()
    };
    assert_eq!(
        first.key,
        UsageSpendKey::Project {
            id: "p1".into(),
            label: "name-p1".into(),
            removed: false
        }
    );
    assert_eq!(counts(first), (tokens(600, 10, 20, 300), 920, 2));
    assert_eq!(
        second.key,
        UsageSpendKey::Project {
            id: "p2".into(),
            label: "name-p2".into(),
            removed: false
        }
    );
    assert_eq!(counts(second), (tokens(60, 0, 0, 30), 90, 2));
    assert!(result.unallocated.is_empty());
    assert_eq!(result.total.equivalent.state, Priced::None);
    assert!(result.rates.is_empty());
    assert!(first.charges.is_none());
}

#[test]
fn rows_by_account_model_and_role_with_unallocated_buckets_kept_apart() {
    let fixture = base();
    let table = empty_table();
    let by_account = run(
        &fixture,
        &table,
        &args(UsageDimension::Account, UsagePeriod::Day),
    );
    let [a1, a2] = &by_account.rows[..] else {
        panic!("{:?}", by_account.rows)
    };
    assert!(
        matches!(&a1.key, UsageSpendKey::Account { id, label, client: ClaudeCode, removed: false } if id == "a1" && label == "a1")
    );
    assert_eq!(counts(a1), (tokens(310, 10, 20, 155), 485, 2));
    assert!(matches!(&a2.key, UsageSpendKey::Account { id, .. } if id == "a2"));
    assert_eq!(counts(a2), (tokens(300, 0, 0, 150), 450, 1));
    assert_eq!(
        a1.charges.as_ref().map(|charges| charges.state),
        Some(UsageChargesState::Unavailable)
    );
    let [none] = &by_account.unallocated[..] else {
        panic!()
    };
    assert_eq!(none.key, UsageSpendKey::NoAccount { client: ClaudeCode });
    assert_eq!(counts(none), (tokens(50, 0, 0, 25), 75, 1));
    assert_eq!(by_account.total.counted_tokens, 1010);

    let by_model = run(
        &fixture,
        &table,
        &args(UsageDimension::Model, UsagePeriod::Day),
    );
    let [m1, m2] = &by_model.rows[..] else {
        panic!()
    };
    assert_eq!(
        m1.key,
        UsageSpendKey::Model {
            client: ClaudeCode,
            model: "m1".into()
        }
    );
    assert_eq!(counts(m1), (tokens(350, 10, 20, 175), 545, 2));
    assert_eq!(
        m2.key,
        UsageSpendKey::Model {
            client: ClaudeCode,
            model: "m2".into()
        }
    );
    let [unknown] = &by_model.unallocated[..] else {
        panic!()
    };
    assert_eq!(unknown.key, UsageSpendKey::NoModel { client: ClaudeCode });
    assert_eq!(counts(unknown), (tokens(10, 0, 0, 5), 15, 1));

    let by_role = run(
        &fixture,
        &table,
        &args(UsageDimension::Role, UsagePeriod::Day),
    );
    let ids: Vec<_> = by_role
        .rows
        .iter()
        .map(|row| match &row.key {
            UsageSpendKey::Role {
                id,
                key,
                label,
                project_id,
                project_label,
                removed,
            } => (
                id.as_str(),
                key.as_str(),
                label.as_str(),
                project_id.as_str(),
                project_label.as_str(),
                *removed,
            ),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        ids,
        [
            ("r1", "dev", "dev", "p1", "name-p1", false),
            ("r2", "review", "review", "p1", "name-p1", false),
            ("r3", "dev", "dev", "p2", "name-p2", false),
        ]
    );
    assert_eq!(
        by_role
            .rows
            .iter()
            .map(|row| row.totals.counted_tokens)
            .collect::<Vec<_>>(),
        [470, 450, 90]
    );
}

#[test]
fn a_null_account_and_an_empty_model_select_the_unallocated_buckets() {
    let fixture = base();
    let table = empty_table();
    let without_account = run(
        &fixture,
        &table,
        &filtered(
            UsageDimension::Account,
            UsageSpendFilter {
                account_id: Some(None),
                ..UsageSpendFilter::default()
            },
        ),
    );
    assert!(without_account.rows.is_empty());
    assert_eq!(without_account.unallocated.len(), 1);
    assert_eq!(without_account.total.counted_tokens, 75);
    assert!(!without_account.coverage.model_filter_ignored);

    let one_account = run(
        &fixture,
        &table,
        &filtered(
            UsageDimension::Account,
            UsageSpendFilter {
                account_id: Some(Some("a2".into())),
                ..UsageSpendFilter::default()
            },
        ),
    );
    assert_eq!(one_account.total.counted_tokens, 450);
    assert!(one_account.unallocated.is_empty());

    let without_model = run(
        &fixture,
        &table,
        &filtered(
            UsageDimension::Model,
            UsageSpendFilter {
                model: Some(String::new()),
                ..UsageSpendFilter::default()
            },
        ),
    );
    assert!(without_model.rows.is_empty());
    assert_eq!(without_model.unallocated.len(), 1);
    assert_eq!(without_model.total.counted_tokens, 15);
    assert!(without_model.coverage.model_filter_ignored);

    let one = run(
        &fixture,
        &table,
        &filtered(
            UsageDimension::Project,
            UsageSpendFilter {
                project_id: Some("p1".into()),
                role_id: Some("r2".into()),
                client: Some(ClaudeCode),
                ..UsageSpendFilter::default()
            },
        ),
    );
    assert_eq!(one.total.counted_tokens, 450);
    let none = run(
        &fixture,
        &table,
        &filtered(
            UsageDimension::Project,
            UsageSpendFilter {
                client: Some(Codex),
                ..UsageSpendFilter::default()
            },
        ),
    );
    assert_eq!((none.total.counted_tokens, none.rows.len()), (0, 0));
}

#[test]
fn an_id_never_stored_is_not_found() {
    let fixture = base();
    for filter in [
        UsageSpendFilter {
            project_id: Some("nobody".into()),
            ..UsageSpendFilter::default()
        },
        UsageSpendFilter {
            role_id: Some("nobody".into()),
            ..UsageSpendFilter::default()
        },
        UsageSpendFilter {
            account_id: Some(Some("nobody".into())),
            ..UsageSpendFilter::default()
        },
    ] {
        let failed = fixture.with(|store| {
            spend(
                store,
                &empty_table(),
                &filtered(UsageDimension::Project, filter),
                AS_OF,
            )
        });
        assert!(matches!(failed, Err(Fail::NotFound(_, ref id)) if id == "nobody"));
    }
    let failed = fixture.with(|store| {
        models(
            store,
            &empty_table(),
            &UsageModelsArgs {
                period: UsagePeriod::Day,
                filter: Some(crate::wire::usage::UsageModelsFilter {
                    project_id: "nobody".into(),
                }),
            },
            AS_OF,
        )
    });
    assert!(matches!(failed, Err(Fail::NotFound("project", _))));
}

#[test]
fn removed_projects_accounts_and_roles_carry_removed() {
    let fixture = Fixture::new();
    fixture.project("p-gone", 10, true);
    fixture.account(crate::usage::fixture::AccountSpec::new(
        "a-gone", ClaudeCode, 1,
    ));
    fixture.role("r-gone", "p-gone", "dev", "Developer", true);
    fixture.with(|store| {
        store
            .connection()
            .execute("UPDATE accounts SET removed_at = 5 WHERE id = 'a-gone'", [])
            .unwrap()
    });
    put(
        &fixture,
        ("p-gone", "r-gone", Some("a-gone")),
        ("m", "s", BASE),
        [5, 0, 0, 5],
    );
    let table = empty_table();
    let project = run(
        &fixture,
        &table,
        &args(UsageDimension::Project, UsagePeriod::Day),
    );
    assert!(matches!(
        &project.rows[0].key,
        UsageSpendKey::Project { removed: true, .. }
    ));
    let account = run(
        &fixture,
        &table,
        &args(UsageDimension::Account, UsagePeriod::Day),
    );
    assert!(matches!(
        &account.rows[0].key,
        UsageSpendKey::Account { removed: true, .. }
    ));
    let role = run(
        &fixture,
        &table,
        &args(UsageDimension::Role, UsagePeriod::Day),
    );
    assert!(matches!(
        &role.rows[0].key,
        UsageSpendKey::Role { removed: true, .. }
    ));
}

#[test]
fn a_limit_folds_the_rows_beyond_it_into_one_rest_row() {
    let fixture = Fixture::new();
    for (index, project) in ["q1", "q2", "q3", "q4", "q5"].into_iter().enumerate() {
        let size = 1000 - 100 * index as u64;
        put(
            &fixture,
            (project, "r", None),
            ("m", ["s1", "s2", "s3", "s4", "s5"][index], BASE),
            [size, 0, 0, 0],
        );
    }
    let result = run(
        &fixture,
        &empty_table(),
        &UsageSpendArgs {
            limit: Some(2),
            ..args(UsageDimension::Project, UsagePeriod::Day)
        },
    );
    assert_eq!(result.rows.len(), 3);
    assert_eq!(result.rows[2].key, UsageSpendKey::Rest { rows: 3 });
    assert_eq!(
        result.rows[2].totals.tokens,
        tokens(800 + 700 + 600, 0, 0, 0)
    );
    assert_eq!(result.total.counted_tokens, 1000 + 900 + 800 + 700 + 600);
    let shown: u64 = result
        .rows
        .iter()
        .map(|row| row.totals.counted_tokens)
        .sum();
    assert_eq!(shown, result.total.counted_tokens);
}

#[test]
fn a_thousand_and_one_rows_give_a_thousand_and_a_rest_row() {
    let fixture = Fixture::new();
    for index in 0..1001_u32 {
        fixture.bucket(BucketSpec {
            session: Box::leak(format!("s{index}").into_boxed_str()),
            terminal: "t-one",
            ..BucketSpec::new(
                Box::leak(format!("q{index:04}").into_boxed_str()),
                "r",
                None,
                "m",
                BASE - HOUR,
                [7, 0, 0, 0],
            )
        });
    }
    let result = run(
        &fixture,
        &empty_table(),
        &args(UsageDimension::Project, UsagePeriod::Day),
    );
    assert_eq!(result.rows.len(), 1001);
    assert_eq!(result.rows[1000].key, UsageSpendKey::Rest { rows: 1 });
    assert_eq!(result.rows[1000].totals.counted_tokens, 7);
    assert_eq!(result.total.counted_tokens, 7 * 1001);
    // Equal sizes: the label, then the id, settle the order.
    assert!(matches!(&result.rows[0].key, UsageSpendKey::Project { id, .. } if id == "q0000"));
    assert!(matches!(&result.rows[999].key, UsageSpendKey::Project { id, .. } if id == "q0999"));
}

fn spend_rate(
    id: &str,
    model: &str,
    from: &str,
    prices: [u64; 4],
    lower_bound: bool,
) -> crate::wire::usage::UsageRate {
    rate(id, ClaudeCode, model, from, prices, lower_bound)
}

fn priced_fixture() -> Fixture {
    let fixture = Fixture::new();
    // 2027-01-10 08:00, 01-03 08:00 and 01-15 08:00 UTC.
    let (tenth, third) = (BASE - 5 * 24 * HOUR, BASE - 12 * 24 * HOUR);
    let (p, r) = ("p1", "r1");
    put(
        &fixture,
        (p, r, None),
        ("claude-example-1", "e1", tenth),
        [1000, 2000, 500, 100],
    );
    put(
        &fixture,
        (p, r, None),
        ("claude-example-1", "e2", third),
        [1000, 0, 0, 100],
    );
    put(
        &fixture,
        (p, r, None),
        ("claude-example-1", "e3", BASE),
        [1, 0, 0, 0],
    );
    put(
        &fixture,
        (p, r, None),
        ("claude-example-2", "e4", BASE),
        [300, 0, 0, 200],
    );
    put(
        &fixture,
        (p, r, None),
        ("claude-example-1-extra", "e5", BASE),
        [40, 0, 0, 10],
    );
    put(
        &fixture,
        (p, r, None),
        ("claude-example-3", "e6", BASE - 2 * HOUR),
        [1, 0, 0, 0],
    );
    put(
        &fixture,
        (p, r, None),
        ("claude-example-3", "e7", BASE - 3 * HOUR),
        [1, 0, 0, 0],
    );
    fixture
}

fn priced_table() -> RateTable {
    table(vec![
        spend_rate(
            "rate-a",
            "claude-example-1",
            "2027-01-01",
            [3_000_000, 3_750_000, 300_000, 15_000_000],
            false,
        ),
        spend_rate(
            "rate-b",
            "claude-example-1",
            "2027-01-10",
            [2_000_000, 2_500_000, 200_000, 10_000_000],
            false,
        ),
        // Starts the day after the bucket at BASE.
        spend_rate(
            "rate-c",
            "claude-example-2",
            "2027-01-16",
            [9_000_000; 4],
            false,
        ),
        spend_rate(
            "rate-d",
            "claude-example-3",
            "2027-01-01",
            [500_000; 4],
            true,
        ),
    ])
}

fn find_model<'a>(result: &'a UsageSpendResult, model: &str) -> &'a UsageSpendRow {
    result
        .rows
        .iter()
        .find(|row| matches!(&row.key, UsageSpendKey::Model { model: found, .. } if found == model))
        .unwrap_or_else(|| panic!("no row for {model}"))
}

#[test]
fn equivalents_are_exact_to_the_micro_unit_on_the_test_table() {
    let fixture = priced_fixture();
    let table = priced_table();
    let result = run(
        &fixture,
        &table,
        &args(UsageDimension::Model, UsagePeriod::Month),
    );
    // e1 at the later entry (4650), e2 at the earlier one (4500), e3 at the later one (2):
    // 9_152_000_000 / 1_000_000 with no rounding.
    let first = find_model(&result, "claude-example-1");
    assert_eq!(
        first.totals.equivalent,
        UsageEquivalent {
            state: Priced::Priced,
            amount_micros: 9152,
            currency: UsageCurrency::Usd,
            unpriced_tokens: 0,
            lower_bound: false,
        }
    );
    assert_eq!(first.rate_ids, ["rate-a", "rate-b"]);
    // An entry that starts the day after the bucket leaves it unpriced.
    let second = find_model(&result, "claude-example-2");
    assert_eq!(second.totals.equivalent.state, Priced::None);
    assert_eq!(second.totals.equivalent.unpriced_tokens, 500);
    assert!(second.rate_ids.is_empty());
    // An id with no entry stays unpriced beside the priced id it shares a prefix with.
    let extra = find_model(&result, "claude-example-1-extra");
    assert_eq!(
        (
            extra.totals.equivalent.state,
            extra.totals.equivalent.unpriced_tokens
        ),
        (Priced::None, 50)
    );
    // Two buckets of half a micro each add to one micro: the division comes once, last.
    let bound = find_model(&result, "claude-example-3");
    assert_eq!(bound.totals.equivalent.amount_micros, 1);
    assert!(bound.totals.equivalent.lower_bound);
    assert_eq!(bound.rate_ids, ["rate-d"]);
    // Two rows with disjoint rate ids.
    assert!(first.rate_ids.iter().all(|id| !bound.rate_ids.contains(id)));

    // The total mixes priced and unpriced buckets.
    assert_eq!(
        result.total.equivalent,
        UsageEquivalent {
            state: Priced::Partial,
            amount_micros: 9153,
            currency: UsageCurrency::Usd,
            unpriced_tokens: 550,
            lower_bound: true,
        }
    );
    let named: Vec<_> = result.rates.iter().map(|rate| rate.id.as_str()).collect();
    assert_eq!(named, ["rate-a", "rate-b", "rate-d"]);

    // By project the one row is partial too.
    let by_project = run(
        &fixture,
        &table,
        &args(UsageDimension::Project, UsagePeriod::Month),
    );
    assert_eq!(
        by_project.rows[0].totals.equivalent,
        result.total.equivalent
    );
    assert_eq!(by_project.rows[0].rate_ids, ["rate-a", "rate-b", "rate-d"]);
}

#[test]
fn half_a_micro_rounds_up_and_less_rounds_down() {
    let fixture = Fixture::new();
    put(
        &fixture,
        ("p1", "r1", None),
        ("claude-example-1", "a", BASE),
        [1, 0, 0, 0],
    );
    put(
        &fixture,
        ("p1", "r1", None),
        ("claude-example-2", "b", BASE),
        [1, 0, 0, 0],
    );
    let table = table(vec![
        spend_rate(
            "rate-a",
            "claude-example-1",
            "2027-01-01",
            [500_000; 4],
            false,
        ),
        spend_rate(
            "rate-b",
            "claude-example-2",
            "2027-01-01",
            [499_999; 4],
            false,
        ),
    ]);
    let result = run(
        &fixture,
        &table,
        &args(UsageDimension::Model, UsagePeriod::Day),
    );
    assert_eq!(
        find_model(&result, "claude-example-1")
            .totals
            .equivalent
            .amount_micros,
        1
    );
    assert_eq!(
        find_model(&result, "claude-example-2")
            .totals
            .equivalent
            .amount_micros,
        0
    );
    assert_eq!(result.total.equivalent.amount_micros, 1);
}

fn tab(
    fixture: &Fixture,
    terminal: &'static str,
    (project, role): (&'static str, &'static str),
    client: AccountClient,
    account: Option<&'static str>,
    span: (i64, Option<i64>),
) {
    // A terminal has its own role: `terminals.role_id` is unique.
    let own = format!("role-{terminal}");
    fixture.role(&own, project, terminal, role, false);
    fixture.tab(
        terminal,
        project,
        Some(&own),
        "running",
        1,
        client,
        account,
        span,
    );
}

fn launch_counts(result: &UsageCoverage) -> Vec<(AccountClient, UsageIntake, u64, u64)> {
    result
        .clients
        .iter()
        .map(|client| {
            (
                client.client,
                client.intake,
                client.launches,
                client.with_usage,
            )
        })
        .collect()
}

fn coverage_fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.project("p1", 10, false);
    fixture.project("p2", 20, false);
    fixture.account(crate::usage::fixture::AccountSpec::new("a1", ClaudeCode, 1));
    fixture.role("r1", "p1", "dev", "dev", false);
    fixture.role("r3", "p2", "dev", "dev", false);
    fixture
}

#[test]
fn a_codex_launch_without_a_bucket_counts_toward_supported_coverage() {
    let fixture = coverage_fixture();
    tab(&fixture, "tc", ("p1", "r1"), Codex, None, (0, None));
    let result = run(
        &fixture,
        &empty_table(),
        &args(UsageDimension::Project, UsagePeriod::Day),
    );
    assert_eq!(
        launch_counts(&result.coverage),
        [(Codex, UsageIntake::Supported, 1, 0)]
    );
    assert!(!result.coverage.model_filter_ignored);
}

#[test]
fn launches_with_and_without_buckets_and_those_across_from() {
    let fixture = coverage_fixture();
    // Two launches of a supported client, one without buckets.
    tab(
        &fixture,
        "tk1",
        ("p1", "r1"),
        ClaudeCode,
        Some("a1"),
        (0, None),
    );
    tab(
        &fixture,
        "tk2",
        ("p1", "r1"),
        ClaudeCode,
        Some("a1"),
        (0, None),
    );
    fixture.bucket(BucketSpec {
        terminal: "tk1",
        ..BucketSpec::new("p1", "r1", Some("a1"), "m", BASE, [1, 0, 0, 0])
    });
    let result = run(
        &fixture,
        &empty_table(),
        &args(UsageDimension::Project, UsagePeriod::Day),
    );
    assert_eq!(
        launch_counts(&result.coverage),
        [(ClaudeCode, UsageIntake::Supported, 2, 1)]
    );

    // A launch that began before `from` and ended after it counts; one that ended before does not.
    tab(
        &fixture,
        "tk3",
        ("p1", "r1"),
        ClaudeCode,
        None,
        (FROM - 5 * HOUR, Some(FROM + HOUR)),
    );
    tab(
        &fixture,
        "tk4",
        ("p1", "r1"),
        ClaudeCode,
        None,
        (FROM - 5 * HOUR, Some(FROM - 1)),
    );
    // One that began at `to` does not.
    tab(&fixture, "tk5", ("p1", "r1"), ClaudeCode, None, (TO, None));
    let result = run(
        &fixture,
        &empty_table(),
        &args(UsageDimension::Project, UsagePeriod::Day),
    );
    assert_eq!(
        launch_counts(&result.coverage),
        [(ClaudeCode, UsageIntake::Supported, 3, 1)]
    );
}

#[test]
fn client_project_role_and_a_null_account_narrow_the_launches_and_a_model_filter_does_not() {
    let fixture = coverage_fixture();
    tab(
        &fixture,
        "t-a1",
        ("p1", "r1"),
        ClaudeCode,
        Some("a1"),
        (0, None),
    );
    tab(
        &fixture,
        "t-none",
        ("p1", "r1"),
        ClaudeCode,
        None,
        (0, None),
    );
    tab(
        &fixture,
        "t-p2",
        ("p2", "r3"),
        ClaudeCode,
        Some("a1"),
        (0, None),
    );
    tab(&fixture, "t-codex", ("p1", "r1"), Codex, None, (0, None));
    let table = empty_table();
    let coverage = |filter: UsageSpendFilter| {
        run(&fixture, &table, &filtered(UsageDimension::Project, filter)).coverage
    };
    assert_eq!(
        launch_counts(&coverage(UsageSpendFilter::default())),
        [
            (ClaudeCode, UsageIntake::Supported, 3, 0),
            (Codex, UsageIntake::Supported, 1, 0),
        ]
    );
    assert_eq!(
        launch_counts(&coverage(UsageSpendFilter {
            client: Some(Codex),
            ..UsageSpendFilter::default()
        })),
        [(Codex, UsageIntake::Supported, 1, 0)]
    );
    assert_eq!(
        launch_counts(&coverage(UsageSpendFilter {
            project_id: Some("p2".into()),
            ..UsageSpendFilter::default()
        })),
        [(ClaudeCode, UsageIntake::Supported, 1, 0)]
    );
    assert_eq!(
        launch_counts(&coverage(UsageSpendFilter {
            role_id: Some("role-t-p2".into()),
            ..UsageSpendFilter::default()
        })),
        [(ClaudeCode, UsageIntake::Supported, 1, 0)]
    );
    assert_eq!(
        launch_counts(&coverage(UsageSpendFilter {
            account_id: Some(None),
            ..UsageSpendFilter::default()
        })),
        [
            (ClaudeCode, UsageIntake::Supported, 1, 0),
            (Codex, UsageIntake::Supported, 1, 0),
        ]
    );
    let by_model = coverage(UsageSpendFilter {
        model: Some("m".into()),
        ..UsageSpendFilter::default()
    });
    assert!(by_model.model_filter_ignored);
    assert_eq!(
        launch_counts(&by_model)
            .iter()
            .map(|row| row.2)
            .sum::<u64>(),
        4
    );
}

fn models_fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.project("p1", 10, false);
    fixture.project("p2", 20, false);
    for (id, project, key) in [
        ("r1", "p1", "dev"),
        ("r2", "p1", "review"),
        ("r3", "p2", "dev"),
    ] {
        fixture.role(id, project, key, key, false);
    }
    let known = "claude-example-1";
    put(
        &fixture,
        ("p1", "r1", None),
        (known, "s1", BASE - 2 * HOUR),
        [10, 0, 0, 5],
    );
    put(
        &fixture,
        ("p1", "r1", None),
        (known, "s1", BASE - HOUR),
        [20, 1, 2, 10],
    );
    // The same session under a second role key, in another terminal.
    fixture.bucket(BucketSpec {
        terminal: "t2",
        session: "s1",
        ..BucketSpec::new("p1", "r2", None, known, BASE, [30, 0, 0, 15])
    });
    put(
        &fixture,
        ("p2", "r3", None),
        (known, "s2", BASE - HOUR),
        [40, 0, 0, 20],
    );
    put(&fixture, ("p1", "r1", None), ("", "s9", BASE), [7, 0, 0, 3]);
    put(
        &fixture,
        ("p1", "r1", None),
        ("claude-example-9", "s5", BASE),
        [8, 0, 0, 2],
    );
    fixture
}

fn run_models(fixture: &Fixture, project: Option<&str>) -> UsageModelsResult {
    let args = UsageModelsArgs {
        period: UsagePeriod::Day,
        filter: project.map(|id| crate::wire::usage::UsageModelsFilter {
            project_id: id.into(),
        }),
    };
    fixture
        .with(|store| models(store, &empty_table(), &args, AS_OF))
        .unwrap_or_else(|_| panic!("usage.models failed"))
}

fn kind_keys(row: &UsageModelRow) -> Vec<(&str, u64)> {
    row.kinds
        .iter()
        .map(|kind| (kind.kind.key.as_str(), kind.measures.sessions))
        .collect()
}

#[test]
fn models_count_sessions_hours_roles_projects_and_kinds_of_a_seeded_ledger() {
    let result = models_fixture_result();
    let models: Vec<_> = result
        .models
        .iter()
        .map(|row| row.model.as_deref())
        .collect();
    // Sample size first; the row without a model comes last whatever its size.
    assert_eq!(
        models,
        [Some("claude-example-1"), Some("claude-example-9"), None]
    );
    let first = &result.models[0];
    assert_eq!(first.client, ClaudeCode);
    let measures = &first.measures;
    assert_eq!(
        (
            measures.sessions,
            measures.usage_hours,
            measures.roles,
            measures.projects
        ),
        (2, 3, 3, 2)
    );
    assert_eq!(measures.tokens, tokens(100, 1, 2, 50));
    assert_eq!(measures.counted_tokens, 152);
    // The session s1 is under both role keys, so it counts in both kinds.
    assert_eq!(kind_keys(first), [("dev", 2), ("review", 1)]);
    let [dev, review] = &first.kinds[..] else {
        panic!()
    };
    assert_eq!(dev.kind.source, UsageKindSource::RoleKey);
    assert_eq!(dev.measures.tokens, tokens(70, 1, 2, 35));
    assert_eq!(
        (
            dev.measures.roles,
            dev.measures.projects,
            dev.measures.usage_hours
        ),
        (2, 2, 2)
    );
    assert_eq!(review.measures.tokens, tokens(30, 0, 0, 15));
    assert_eq!(
        (
            review.measures.roles,
            review.measures.projects,
            review.measures.usage_hours
        ),
        (1, 1, 1)
    );
    // The kinds' tokens add up to the model's.
    let sum = |pick: fn(&AdapterTokens) -> u64| {
        first
            .kinds
            .iter()
            .map(|kind| pick(&kind.measures.tokens))
            .sum::<u64>()
    };
    assert_eq!(sum(|t| t.input_tokens), measures.tokens.input_tokens);
    assert_eq!(
        sum(|t| t.cache_read_tokens),
        measures.tokens.cache_read_tokens
    );
    assert_eq!(
        sum(|t| t.cache_write_tokens),
        measures.tokens.cache_write_tokens
    );
    assert_eq!(sum(|t| t.output_tokens), measures.tokens.output_tokens);
    // A session counted in two kinds is still one session of the model.
    assert_eq!(measures.sessions, 2);

    let unknown = &result.models[2];
    assert_eq!(unknown.measures.sessions, 1);
    assert_eq!(unknown.measures.tokens, tokens(7, 0, 0, 3));
    assert_eq!(result.outcomes.state, UsageOutcomesState::Unavailable);
    assert_eq!(result.outcomes.reason, UsageOutcomesReason::NoTaskJournal);
    assert_eq!((result.from, result.to), (timestamp(FROM), timestamp(TO)));
}

fn models_fixture_result() -> UsageModelsResult {
    run_models(&models_fixture(), None)
}

#[test]
fn models_of_one_project_leave_the_others_out() {
    let result = run_models(&models_fixture(), Some("p1"));
    let first = &result.models[0];
    assert_eq!(first.measures.sessions, 1);
    assert_eq!(first.measures.projects, 1);
    assert_eq!(first.measures.tokens, tokens(60, 1, 2, 30));
    // Equal samples: more counted tokens first.
    assert_eq!(kind_keys(first), [("dev", 1), ("review", 1)]);
    assert_eq!(
        (
            first.kinds[0].measures.counted_tokens,
            first.kinds[1].measures.counted_tokens
        ),
        (47, 45)
    );
}

/// What SQLite says it will do for `sql` (usage.md 5.9): its plan lines, joined.
fn plan(fixture: &Fixture, sql: &str, project: bool) -> String {
    use rusqlite::types::Value;
    let mut bound = vec![
        Value::Integer(FROM),
        Value::Integer(TO),
        Value::Null,
        Value::Null,
        Value::Integer(0),
        Value::Null,
    ];
    if project {
        bound.push(Value::Text("p1".into()));
    }
    fixture.with(|store| {
        let mut statement = store
            .connection()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        statement
            .query_map(rusqlite::params_from_iter(bound), |row| {
                row.get::<_, String>("detail")
            })
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[test]
fn a_projects_reads_search_its_index_and_the_global_reads_scan() {
    let fixture = Fixture::new();
    let project = plan(&fixture, &crate::store::ledger_sql(true), true);
    assert!(
        project.contains(
            "USING INDEX usage_buckets_project_hour (project_id=? AND hour>? AND hour<?)"
        ),
        "{project}"
    );
    let global = plan(&fixture, &crate::store::ledger_sql(false), false);
    assert!(global.contains("SCAN usage_buckets"), "{global}");
    assert!(!global.contains("usage_buckets_project_hour"), "{global}");
    // The launches of a project start from its terminals, not from every generation.
    let launches = plan(&fixture, &crate::store::launches_sql(true), true);
    assert!(launches.contains("terminals_project"), "{launches}");
    assert!(
        !launches.contains("SCAN g") && !launches.contains("SCAN generations"),
        "{launches}"
    );
}

#[test]
fn a_project_filter_gives_the_same_rows_as_the_global_read_narrowed_by_hand() {
    let fixture = base();
    let table = empty_table();
    let one = run(
        &fixture,
        &table,
        &filtered(
            UsageDimension::Role,
            UsageSpendFilter {
                project_id: Some("p2".into()),
                ..UsageSpendFilter::default()
            },
        ),
    );
    assert_eq!(one.total.counted_tokens, 90);
    assert_eq!(one.rows.len(), 1);
    assert!(matches!(&one.rows[0].key, UsageSpendKey::Role { id, .. } if id == "r3"));
}

#[test]
fn project_account_matrix_keeps_unknown_accounts_and_period_totals() {
    let request = serde_json::to_value(args(UsageDimension::Project, UsagePeriod::Day)).unwrap();
    let mut matrix_request = request.clone();
    matrix_request["matrix"] = serde_json::json!(true);
    let result = run(
        &base(),
        &empty_table(),
        &serde_json::from_value(matrix_request).expect("matrix request"),
    );
    let result = serde_json::to_value(result).unwrap();
    let matrix = &result["matrix"];
    let columns = matrix["columns"].as_array().expect("account columns");
    assert_eq!(columns.len(), 3);
    assert_eq!(
        columns
            .iter()
            .map(|column| column["counted_tokens"].as_u64().unwrap())
            .sum::<u64>(),
        result["total"]["counted_tokens"].as_u64().unwrap()
    );
    let unknown = columns
        .iter()
        .position(|column| column["key"]["kind"] == "no_account")
        .unwrap();
    assert_eq!(columns[unknown]["counted_tokens"], 75);
    let rows = matrix["rows"].as_array().unwrap();
    assert_eq!(rows[0]["cells"].as_array().unwrap().len(), 2);
    let cell = rows[1]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cell| cell["column"] == unknown)
        .unwrap();
    assert_eq!(cell["counted_tokens"], 75);
}

#[test]
fn task_kind_totals_include_all_recorded_assignments_and_respect_project_scope() {
    let fixture = base();
    let old = AS_OF - 500 * 24 * HOUR;
    fixture.with(|store| {
        let db = store.connection();
        for (task, project, kind, at) in [
            ("a", "p1", "implementation", old),
            ("b", "p1", "research", AS_OF),
            ("c", "p2", "research", AS_OF),
        ] {
            db.execute(
                "INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,close,created_by,
                                    created_at,opened_at,updated_at,closed_at)
                 VALUES (?1,?2,?1,?1,?3,'closed','merge',json_object('outcome','merged'),'{}',
                         ?4,?4,?4,?4)",
                rusqlite::params![task, project, kind, at],
            )
            .unwrap();
            for (purpose, id) in [("work", format!("{task}-work")), ("review", format!("{task}-review"))] {
                db.execute(
                    "INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at,ended_at)
                     VALUES (?1,?2,?3,?4,1,'{}',?5,?5)",
                    rusqlite::params![id, task, if project == "p1" { "r1" } else { "r3" }, purpose, at],
                )
                .unwrap();
                db.execute(
                    "INSERT INTO task_usage (assignment_id,terminal_id,generation,model,input_tokens,
                                             cache_read_tokens,cache_write_tokens,output_tokens)
                     VALUES (?1,?1,1,'model',10,1000,20,30)",
                    [&id],
                )
                .unwrap();
            }
        }
    });
    let mut request =
        serde_json::to_value(args(UsageDimension::Project, UsagePeriod::Day)).unwrap();
    request["task_kinds"] = serde_json::json!(true);
    let spend = |value| {
        serde_json::to_value(run(
            &fixture,
            &empty_table(),
            &serde_json::from_value(value).expect("task kind spend request"),
        ))
        .unwrap()
    };
    let all = spend(request.clone());
    assert_eq!(
        all["task_kinds"],
        serde_json::json!([
            {"kind":"implementation","tasks":1,"counted_tokens":120},
            {"kind":"research","tasks":2,"counted_tokens":240}
        ]),
    );
    request["filter"] = serde_json::json!({"project_id": "p1"});
    let project = spend(request);
    assert_eq!(
        project["task_kinds"],
        serde_json::json!([
            {"kind":"implementation","tasks":1,"counted_tokens":120},
            {"kind":"research","tasks":1,"counted_tokens":120}
        ]),
    );
}

#[test]
fn calendar_month_marks_the_limits_of_launch_coverage() {
    let fixture = Fixture::new();
    let month = |value: &str| serde_json::from_value(serde_json::json!(value)).unwrap();
    let run_month = |value| {
        run(
            &fixture,
            &empty_table(),
            &args(UsageDimension::Project, month(value)),
        )
        .month_coverage
        .unwrap()
    };
    let old = run_month("2026-09");
    assert!(old.retained_from.is_some());
    assert_eq!(old.launch_history_partial, Some(true));
    let recent = run_month("2026-12");
    assert_eq!(recent.launch_history_partial, None);
}

#[test]
fn calendar_month_uses_local_midnight_at_plus_seven() {
    let fixture = Fixture::new();
    let parse = |date| chrono::DateTime::parse_from_rfc3339(date).unwrap();
    let zone = chrono::FixedOffset::east_opt(7 * 3600).unwrap();
    let local_now = parse("2026-12-02T05:00:00Z").with_timezone(&zone);
    for (hour, session, input) in [
        ("2026-10-31T17:00:00Z", "november", 17),
        ("2026-11-30T18:00:00Z", "december", 18),
    ] {
        put(
            &fixture,
            ("p1", "dev", None),
            ("model", session, parse(hour).timestamp_millis()),
            [input, 0, 0, 0],
        );
    }
    let table = empty_table();
    let usage = |value: &str| {
        let month = serde_json::from_value(serde_json::json!(value)).unwrap();
        fixture
            .with(|store| {
                spend_in_zone(
                    store,
                    &table,
                    &args(UsageDimension::Project, month),
                    local_now.timestamp_millis(),
                    &|instant| instant.with_timezone(&zone).date_naive(),
                )
            })
            .unwrap_or_else(|_| panic!("calendar spend failed"))
    };
    let december = usage("2026-12");
    assert_eq!(december.total.counted_tokens, 18, "December at +07");
    let november = usage("2026-11");
    assert_eq!(november.total.counted_tokens, 17, "November at +07");
    assert_eq!(
        november.month_coverage.unwrap().first_recorded_hour,
        Some(timestamp(parse("2026-10-31T17:00:00Z").timestamp_millis()))
    );
}

#[test]
fn calendar_month_resolves_each_boundary_with_its_own_dst_offset() {
    let fixture = Fixture::new();
    let parse = |date| chrono::DateTime::parse_from_rfc3339(date).unwrap().to_utc();
    let before = chrono::FixedOffset::west_opt(4 * 3600).unwrap();
    let after = chrono::FixedOffset::west_opt(5 * 3600).unwrap();
    let fallback = parse("2026-11-01T06:00:00Z");
    let local_date = |instant: DateTime<Utc>| {
        instant
            .with_timezone(if instant < fallback { &before } else { &after })
            .date_naive()
    };
    let result = fixture
        .with(|store| {
            let month = serde_json::from_str(r#""2026-11""#).unwrap();
            spend_in_zone(
                store,
                &empty_table(),
                &args(UsageDimension::Project, month),
                parse("2026-12-02T12:00:00Z").timestamp_millis(),
                &local_date,
            )
        })
        .unwrap_or_else(|_| panic!("calendar spend failed"));
    assert_eq!(result.from, "2026-11-01T04:00:00.000Z");
    assert_eq!(result.to, "2026-12-01T05:00:00.000Z");
    assert_eq!(
        result.month_coverage.unwrap().retained_from,
        Some(result.from)
    );
}

#[test]
fn partial_boundary_assigns_each_bucket_by_its_start() {
    let fixture = Fixture::new();
    let parse = |date| {
        chrono::DateTime::parse_from_rfc3339(date)
            .unwrap()
            .timestamp_millis()
    };
    let zone = chrono::FixedOffset::east_opt(5 * 3600 + 30 * 60).unwrap();
    for (hour, session, input) in [
        ("2026-11-30T18:00:00Z", "november", 18),
        ("2026-11-30T19:00:00Z", "december", 19),
    ] {
        put(
            &fixture,
            ("p1", "dev", None),
            ("model", session, parse(hour)),
            [input, 0, 0, 0],
        );
    }
    let table = empty_table();
    let usage = |month: &str, at| {
        fixture.with(|store| {
            let month = serde_json::from_value(serde_json::json!(month)).unwrap();
            spend_in_zone(
                store,
                &table,
                &args(UsageDimension::Project, month),
                parse(at),
                &|instant| instant.with_timezone(&zone).date_naive(),
            )
        })
    };
    let before_midnight = "2026-11-30T18:25:00Z";
    assert!(matches!(
        usage("2026-12", before_midnight),
        Err(Fail::InvalidPeriod(_))
    ));
    let november = usage("2026-11", before_midnight).unwrap_or_else(|_| panic!("November"));
    assert_eq!(november.total.counted_tokens, 18);
    let calendar = november.calendar.unwrap();
    assert_eq!(String::from(calendar.months[0]), "2026-11");
    assert_eq!(calendar.refresh_at, "2026-11-30T18:30:00.000Z");
    let after_midnight = usage("2026-12", "2026-11-30T18:45:00Z")
        .unwrap_or_else(|_| panic!("December before its first bucket starts"));
    assert_eq!(after_midnight.from, after_midnight.to);
    assert!(
        after_midnight
            .month_coverage
            .unwrap()
            .retained_from
            .is_some()
    );
    let december = usage("2026-12", "2026-11-30T19:10:00Z").unwrap_or_else(|_| panic!("December"));
    assert_eq!(december.from, "2026-11-30T19:00:00.000Z");
    assert_eq!(december.total.counted_tokens, 19);
    assert_eq!(
        String::from(december.calendar.unwrap().months[0]),
        "2026-12"
    );
}
