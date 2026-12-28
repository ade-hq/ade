use super::*;
use crate::{
    store::spending::{Scope, Totals},
    usage::holds::{PricedModel, PricedResponses, RequestBounds},
    wire::{accounts::SpendPeriod, usage::UsageMicros},
};

const ACCOUNT: &str = "paid-test-account";
const MODEL: &str = "synthetic-paid-model";

fn paid_fixture(held: bool) -> (Fixture, Generation, Transcript) {
    let fixture = fixture();
    let state = generation();
    let path = fixture.root.path().join(format!("{SESSION}.jsonl"));
    fs::write(&path, "").unwrap();
    let transcript = Transcript {
        path,
        session_id: SESSION.into(),
    };
    add_cursor(&fixture.store.connection, TERMINAL, 1, &transcript.path, 0).unwrap();
    let db = &fixture.store.connection;
    db.execute(
        "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical,
         home_file_id, home_location, home_origin, projection, sign_in, created_at, updated_at)
         VALUES (?1, 'claude_code', ?1, 'api_key', ?1, ?1, ?1, 'ade', 'created', 'none', '{}', 1, 1)",
        [ACCOUNT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO account_spending (account_id, revision, enabled, limit_minor, period,
              consent_actor, consent_at, consent_revision)
         VALUES (?1, 1, 1, 400, 'month', 'owner', 1, 1)",
        [ACCOUNT],
    )
    .unwrap();
    let profile = PricedResponses {
        models: [(
            MODEL.into(),
            PricedModel {
                bounds: RequestBounds {
                    input_tokens: 200_000,
                    output_tokens: 32_000,
                    continuing_responses: 2,
                },
                rates: UsageMicros {
                    input: 4_000_000,
                    cache_write: 5_000_000,
                    cache_read: 400_000,
                    output: 20_000_000,
                },
                long: None,
            },
        )]
        .into(),
    };
    db.execute(
        "UPDATE generations SET launch = json_set(launch, '$.account_id', ?2,
            '$.spending_profile', json(?3)) WHERE terminal_id = ?1 AND n = 1",
        params![TERMINAL, ACCOUNT, serde_json::to_string(&profile).unwrap()],
    )
    .unwrap();
    if held {
        db.execute(
            "INSERT INTO spending_holds (terminal_id, generation, line_id, account_id,
             model, amount_minor, created_at) VALUES (?1, 1, 'main', ?2, ?3, 164, ?4)",
            params![TERMINAL, ACCOUNT, MODEL, now()],
        )
        .unwrap();
    }
    (fixture, state, transcript)
}

fn append(transcript: &Transcript, id: &str, output: u64, completed: bool) -> u64 {
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&transcript.path)
        .unwrap();
    let row = serde_json::json!({
        "type":"assistant",
        "message": {
            "id": id,
            "model": MODEL,
            "stop_reason": completed.then_some("end_turn"),
            "usage": {"input_tokens": 0, "output_tokens": output},
        }
    });
    writeln!(file, "{row}").unwrap();
    file.metadata().unwrap().len()
}

fn totals(store: &Store) -> Totals {
    spending::totals(
        &store.connection,
        ACCOUNT,
        Scope::Account,
        &SpendPeriod::Month,
        now(),
    )
    .unwrap()
}

fn stopped(store: &Store) -> Option<(String, String)> {
    store
        .connection
        .query_row(
            "SELECT json_extract(launch, '$.spending_stop.reason'),
                json_extract(launch, '$.spending_stop.line_id')
         FROM generations WHERE terminal_id = ?1 AND n = 1
           AND json_type(launch, '$.spending_stop') = 'object'",
            [TERMINAL],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .unwrap()
}

#[test]
fn complete_responses_after_an_unresolved_record_still_book_without_renewing() {
    let (mut fixture, state, transcript) = paid_fixture(true);
    append(&transcript, "unfinished", 100, false);
    append(&transcript, "later-completed", 10_000, true);
    append(&transcript, "also-completed", 5_000, true);
    let end = append(&transcript, "later-completed", 11_000, true);
    fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, true, end)
        .unwrap();

    assert_eq!(
        stopped(&fixture.store),
        Some(("spend_unread".into(), "main".into()))
    );
    assert_eq!(cursor(&fixture.store, &transcript.path) as u64, end);
    // The unknown 164-cent answer stays charged. The two complete ones cost 22 and 10 cents.
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 196,
            held: 0
        }
    );
}

#[test]
fn a_failed_cursor_write_rolls_back_the_charge_and_the_renewal_together() {
    let (mut fixture, state, transcript) = paid_fixture(true);
    let partial_end = append(&transcript, "answer", 100, false);
    fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, false, partial_end)
        .unwrap();
    assert_eq!(cursor(&fixture.store, &transcript.path) as u64, partial_end);
    fixture
        .store
        .connection
        .execute_batch(
            "CREATE TRIGGER fail_cursor_write BEFORE UPDATE OF read_bytes ON adapter_cursors
         BEGIN SELECT RAISE(ABORT, 'fixture cursor write interruption'); END;",
        )
        .unwrap();
    let end = append(&transcript, "answer", 10_000, true);
    let failed = fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, true, end);
    assert!(
        failed
            .unwrap_err()
            .to_string()
            .contains("fixture cursor write interruption")
    );
    assert_eq!(cursor(&fixture.store, &transcript.path) as u64, partial_end);
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 0,
            held: 164
        }
    );
    let unfinished: String = fixture
        .store
        .connection
        .query_row("SELECT unfinished_id FROM spending_holds", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(unfinished, "answer");
    fixture
        .store
        .connection
        .execute_batch("DROP TRIGGER fail_cursor_write")
        .unwrap();

    let Fixture {
        root: _root,
        _platform,
        _guard,
        store,
    } = fixture;
    drop(store);
    let mut reopened = Store::open(_platform.paths.as_ref(), &_guard).unwrap();
    reopened
        .connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    for _ in 0..2 {
        reopened
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
    }
    assert_eq!(cursor(&reopened, &transcript.path) as u64, end);
    // 10,000 output tokens at $20/M cost 20 cents. Two 164-cent full answers stay held.
    assert_eq!(
        totals(&reopened),
        Totals {
            spent: 20,
            held: 328
        }
    );
    let unfinished: Option<String> = reopened
        .connection
        .query_row("SELECT unfinished_id FROM spending_holds", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(unfinished, None);
}

#[test]
fn a_paid_transcript_without_a_hold_records_which_line_must_stop() {
    let (mut fixture, state, transcript) = paid_fixture(false);
    let end = append(&transcript, "unreserved", 10_000, true);
    fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, false, end)
        .unwrap();
    assert_eq!(
        fixture
            .store
            .spending_stop_reason(TERMINAL, 1)
            .unwrap()
            .as_deref(),
        Some("spend_unread"),
    );
    assert_eq!(
        stopped(&fixture.store),
        Some(("spend_unread".into(), "main".into()))
    );
    assert_eq!(cursor(&fixture.store, &transcript.path) as u64, end);
}

#[test]
fn an_observed_paid_transcript_that_disappears_stops_and_keeps_its_hold() {
    let (mut fixture, state, transcript) = paid_fixture(true);
    let end = append(&transcript, "unreadable", 10_000, true);
    fs::remove_file(&transcript.path).unwrap();

    let result = fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, true, end)
        .unwrap();
    assert!(result.unreadable);
    assert_eq!(
        stopped(&fixture.store),
        Some(("spend_unread".into(), "main".into()))
    );
    assert_eq!(cursor(&fixture.store, &transcript.path), 0);
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 164,
            held: 0
        }
    );
}
