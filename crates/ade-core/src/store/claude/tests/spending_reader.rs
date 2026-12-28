use super::*;
use crate::{
    agents::turn_end::TurnOutcome,
    store::spending::{Scope, Totals},
    usage::holds::{PricedModel, PricedResponses, RequestBounds},
    wire::{accounts::SpendPeriod, usage::UsageMicros},
};

const ACCOUNT: &str = "paid-test-account";
const MODEL: &str = "synthetic-paid-model";
const SLOT: &str = "fixture-store-entry";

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
         home_file_id, home_location, home_origin, projection, sign_in, created_at, updated_at, key_binding)
         VALUES (?1, 'claude_code', ?1, 'api_key', ?1, ?1, ?1, 'ade', 'created', 'none', '{}',
                 1, 1, json_object('slot', ?2))",
        [ACCOUNT, SLOT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO account_spending (account_id, revision, enabled, limit_minor, period,
              consent_actor, consent_at, consent_revision, key_slot)
         VALUES (?1, 1, 1, 400, 'month', 'owner', 1, 1, ?2)",
        [ACCOUNT, SLOT],
    )
    .unwrap();
    let profile = PricedResponses {
        models: [(MODEL, 20_000_000), ("dearer-model", 30_000_000)]
            .into_iter()
            .map(|(model, output)| {
                (
                    model.into(),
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
                            output,
                        },
                        long: None,
                    },
                )
            })
            .collect(),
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
             key_slot, project_id, model, amount_minor, created_at)
             VALUES (?1, 1, 'main', ?2, ?3, 'project-1', ?4, 164, ?5)",
            params![TERMINAL, ACCOUNT, SLOT, MODEL, now()],
        )
        .unwrap();
    }
    (fixture, state, transcript)
}

fn append(transcript: &Transcript, id: &str, output: u64, completed: bool) -> u64 {
    append_model(transcript, id, MODEL, output, completed)
}

fn append_model(
    transcript: &Transcript,
    id: &str,
    model: &str,
    output: u64,
    completed: bool,
) -> u64 {
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&transcript.path)
        .unwrap();
    let row = serde_json::json!({
        "type":"assistant",
        "message": {
            "id": id,
            "model": model,
            "stop_reason": completed.then_some("end_turn"),
            "usage": {"input_tokens": 0, "output_tokens": output},
        }
    });
    writeln!(file, "{row}").unwrap();
    file.metadata().unwrap().len()
}

fn assign(store: &Store, task: &str, started: Millis, ended: Option<Millis>) {
    let db = &store.connection;
    db.execute(
        "INSERT INTO tasks (id, project_id, key, title, kind, state, last_step,
                            created_by, created_at, opened_at, updated_at)
         VALUES (?1, 'project-1', ?1, ?1, 'implementation', 'open', '{}', '{}', ?2, ?2, ?2)",
        params![task, started],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor,
                                       started_at, ended_at)
         VALUES (?1, ?1, ?2, 'work', 1, '{}', ?3, ?4)",
        params![task, ROLE, started, ended],
    )
    .unwrap();
    db.execute(
        "INSERT INTO assignment_generations (assignment_id, terminal_id, generation, client,
                                             vendors, started_at, ended_at)
         VALUES (?1, ?2, 1, 'claude_code', '[]', ?3, ?4)",
        params![task, TERMINAL, started, ended],
    )
    .unwrap();
}

fn charge_attribution(store: &Store, id: &str) -> (String, String, String, i64) {
    store
        .connection
        .query_row(
            "SELECT account_id, project_id, task_id, amount_minor FROM spending_charges
             WHERE record_id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
}

fn usage_count(store: &Store, id: &str) -> i64 {
    store
        .connection
        .query_row(
            "SELECT count(*) FROM usage_records WHERE record_id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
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
fn gateway_and_transcript_observations_charge_the_same_answer_once() {
    use crate::store::spending::{Hold, Line};

    let (mut fixture, state, transcript) = paid_fixture(false);
    fixture
        .store
        .connection
        .execute(
            "UPDATE generations SET launch = json_set(launch, '$.spending_gateway', json('true'))
             WHERE terminal_id = ?1 AND n = 1",
            [TERMINAL],
        )
        .unwrap();
    let hold = Hold {
        line: Line {
            terminal_id: TERMINAL,
            generation: 1,
            id: "gateway-answer",
        },
        account_id: ACCOUNT,
        key_slot: Some(SLOT),
        project_id: Some("project-1"),
        task_id: None,
        model: MODEL,
        amount_minor: 164,
        created_at: now(),
    };
    assert!(
        fixture
            .store
            .reserve_gateway(&hold, "claude_code")
            .unwrap()
            .is_none()
    );
    fixture
        .store
        .finish_gateway(&hold, "claude_code", Some(20), false, now())
        .unwrap();
    let end = append(&transcript, "transcript-answer", 10_000, true);
    for _ in 0..2 {
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
        assert_eq!(usage_count(&fixture.store, "gateway-answer"), 1);
        assert_eq!(usage_count(&fixture.store, "transcript-answer"), 1);
        assert_eq!(totals(&fixture.store), Totals { spent: 20, held: 0 });
    }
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
    assert_eq!(usage_count(&fixture.store, "answer"), 0);
    assert_eq!(totals(&fixture.store).held, 164);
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
    assert_eq!(usage_count(&reopened, "answer"), 1);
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
fn a_paid_transcript_without_a_hold_books_the_answer_and_names_the_line() {
    let (mut fixture, state, transcript) = paid_fixture(false);
    assign(&fixture.store, "assigned-task", now() - 1, None);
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
    assert_eq!(
        charge_attribution(&fixture.store, "unreserved"),
        (
            ACCOUNT.into(),
            "project-1".into(),
            "assigned-task".into(),
            20
        )
    );
    assert_eq!(totals(&fixture.store), Totals { spent: 20, held: 0 });
}

#[test]
fn an_unpriced_model_keeps_booking_complete_answers_at_the_highest_rate() {
    let (mut fixture, state, transcript) = paid_fixture(true);
    append_model(&transcript, "unknown-one", "unlisted-model", 10_000, true);
    let end = append_model(&transcript, "unknown-two", "unlisted-model", 5_000, true);
    fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, true, end)
        .unwrap();
    assert_eq!(
        stopped(&fixture.store),
        Some(("spend_unread".into(), "main".into()))
    );
    // The 164-cent reservation stays charged. The complete answers add 30 and 15 cents.
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 209,
            held: 0
        }
    );
}

#[test]
fn a_repeated_unreserved_response_raises_its_charge_and_leaves_later_answers_readable() {
    let (mut fixture, state, transcript) = paid_fixture(false);
    append(&transcript, "first", 10_000, true);
    append(&transcript, "first", 11_000, true);
    let end = append(&transcript, "next", 5_000, true);
    fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, true, end)
        .unwrap();
    let mut query = fixture
        .store
        .connection
        .prepare("SELECT record_id, amount_minor FROM spending_charges ORDER BY record_id")
        .unwrap();
    let charges = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(charges, [("first".to_owned(), 22), ("next".to_owned(), 10)]);
    assert_eq!(cursor(&fixture.store, &transcript.path) as u64, end);
    assert_eq!(totals(&fixture.store), Totals { spent: 32, held: 0 });
}

#[test]
fn folder_keys_and_prepaid_accounts_can_renew_a_hold_without_a_linked_slot() {
    for kind in ["api_key", "prepaid"] {
        for enabled in [true, false] {
            let (mut fixture, state, transcript) = paid_fixture(true);
            let db = &fixture.store.connection;
            db.execute(
                "UPDATE accounts SET kind = ?1, home_origin = 'adopted', key_binding = NULL",
                [kind],
            )
            .unwrap();
            db.execute(
                "UPDATE account_spending SET enabled = ?1, key_slot = NULL",
                [enabled],
            )
            .unwrap();
            db.execute("UPDATE spending_holds SET key_slot = NULL", [])
                .unwrap();
            let end = append(&transcript, "answer", 10_000, true);
            fixture
                .store
                .drain_claude(TERMINAL, &state, &transcript, false, end)
                .unwrap();
            let expected = (!enabled).then(|| ("key_spending_off".into(), "main".into()));
            assert_eq!(
                stopped(&fixture.store),
                expected,
                "{kind} enabled={enabled}"
            );
            assert_eq!(
                totals(&fixture.store),
                Totals {
                    spent: 20,
                    held: if enabled { 328 } else { 0 }
                }
            );
        }
    }
}

#[test]
fn renewal_uses_the_current_task_while_the_answer_pays_under_the_previous_task() {
    let (mut fixture, state, transcript) = paid_fixture(true);
    let at = now();
    assign(&fixture.store, "first-task", at - 2, Some(at - 1));
    assign(&fixture.store, "next-task", at - 1, None);
    fixture
        .store
        .connection
        .execute("UPDATE spending_holds SET task_id = 'first-task'", [])
        .unwrap();
    let end = append(&transcript, "from-first-task", 10_000, true);
    fixture
        .store
        .drain_claude(TERMINAL, &state, &transcript, false, end)
        .unwrap();
    assert_eq!(
        charge_attribution(&fixture.store, "from-first-task"),
        (ACCOUNT.into(), "project-1".into(), "first-task".into(), 20)
    );
    let hold = fixture
        .store
        .connection
        .query_row(
            "SELECT task_id, amount_minor FROM spending_holds",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap();
    assert_eq!(hold, ("next-task".into(), 328));
    assert_eq!(stopped(&fixture.store), None);
}

#[test]
fn renewal_books_the_answer_and_names_why_the_account_can_no_longer_pay() {
    for (change, reason) in [
        (
            "UPDATE account_spending SET enabled = 0",
            "key_spending_off",
        ),
        (
            "UPDATE account_spending SET enabled = 0, restored = 1",
            "key_spending_restored",
        ),
        (
            "UPDATE account_spending SET enabled = 0, replaced = 1",
            "key_spending_replaced",
        ),
        ("UPDATE accounts SET removed_at = 1", "key_spending_off"),
        ("UPDATE accounts SET key_binding = NULL", "key_spending_off"),
        (
            "UPDATE accounts SET key_binding = json_object('slot', 'different-entry')",
            "key_spending_replaced",
        ),
    ] {
        let (mut fixture, state, transcript) = paid_fixture(true);
        fixture.store.connection.execute(change, []).unwrap();
        let end = append(&transcript, "answer", 10_000, true);
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        assert_eq!(
            stopped(&fixture.store),
            Some((reason.into(), "main".into())),
            "{change}"
        );
        assert_eq!(totals(&fixture.store), Totals { spent: 20, held: 0 });
    }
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
    assert!(!result.waiting_for_paid_file);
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

#[test]
fn a_transient_transcript_open_error_preserves_the_hold_and_recovers() {
    let (mut fixture, mut state, transcript) = paid_fixture(true);
    let end = append(&transcript, "answer", 10_000, true);
    let saved = transcript.path.with_extension("saved");
    fs::rename(&transcript.path, &saved).unwrap();
    // Windows refuses the open. Unix opens the directory and refuses the read.
    fs::create_dir(&transcript.path).unwrap();
    state.usage_ends.insert(transcript.path.clone(), end);

    let result = fixture
        .store
        .reconcile_observed_usage(TERMINAL, &state, true, now())
        .unwrap();
    assert!(result.waiting_for_paid_file);
    assert!(!result.unreadable);
    assert_eq!(stopped(&fixture.store), None);
    assert_eq!(cursor(&fixture.store, &transcript.path), 0);
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 0,
            held: 164
        }
    );
    let path = path_text(&transcript.path).unwrap();
    assert!(
        PaidReader::read(&fixture.store.connection, TERMINAL, 1)
            .unwrap()
            .unwrap()
            .had_open_failure(path)
    );

    fs::remove_dir(&transcript.path).unwrap();
    fs::rename(saved, &transcript.path).unwrap();
    let recovered = fixture
        .store
        .reconcile_observed_usage(TERMINAL, &state, false, now())
        .unwrap();
    assert!(!recovered.waiting_for_paid_file);
    assert_eq!(stopped(&fixture.store), None);
    assert_eq!(cursor(&fixture.store, &transcript.path) as u64, end);
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 20,
            held: 328
        }
    );
    assert!(
        !PaidReader::read(&fixture.store.connection, TERMINAL, 1)
            .unwrap()
            .unwrap()
            .had_open_failure(path)
    );
}

#[test]
fn a_transcript_locked_at_exit_counts_as_spent_from_that_exit() {
    let (mut fixture, mut state, transcript) = paid_fixture(true);
    let end = append(&transcript, "answer", 10_000, true);
    let saved = transcript.path.with_extension("saved");
    fs::rename(&transcript.path, &saved).unwrap();
    fs::create_dir(&transcript.path).unwrap();
    state.usage_ends.insert(transcript.path.clone(), end);

    state.home = fixture.root.path().into();
    state.binding.session.verification = AdapterVerification::Verified;
    let ended = now();
    fixture
        .store
        .finalize_claude_usage(TERMINAL, &mut state, ended)
        .unwrap();
    assert_eq!(unresolved_at(&fixture.store), Some(ended));
    assert!(state.binding.notes.contains(&AdapterNote::UsageUnreadable));
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 164,
            held: 0
        }
    );
    assert_eq!(cursor(&fixture.store, &transcript.path), 0);

    fs::remove_dir(&transcript.path).unwrap();
    fs::rename(saved, &transcript.path).unwrap();
    fixture
        .store
        .finalize_claude_usage(TERMINAL, &mut state, ended)
        .unwrap();
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 184,
            held: 0
        }
    );
    assert_eq!(cursor(&fixture.store, &transcript.path) as u64, end);
}

#[test]
fn the_first_open_failure_in_recovery_counts_as_spent_from_the_saved_exit() {
    let (mut fixture, mut state, transcript) = paid_fixture(true);
    let end = append(&transcript, "answer", 10_000, true);
    fs::remove_file(&transcript.path).unwrap();
    fs::create_dir(&transcript.path).unwrap();
    state.home = fixture.root.path().into();
    state.usage_ends.insert(transcript.path, end);
    state.confirmation = Some(Confirmation::Confirmed(
        crate::claude::SessionStartEvidence {
            generation: 1,
            source: crate::claude::StartSource::Startup,
            session_id: SESSION.into(),
            transcript_path: None,
        },
    ));
    let ended = now() - 60_000;
    fixture
        .store
        .connection
        .execute(
            "UPDATE generations SET state = 'ended', ended_at = ?1, end_reason = 'core_crash',
                launch = json_set(launch, '$.adapter', json(?2))",
            params![ended, serde_json::to_string(&state).unwrap()],
        )
        .unwrap();
    fixture
        .store
        .connection
        .execute("UPDATE spending_holds SET created_at = ?1", [ended - 1])
        .unwrap();

    fixture.store.recover_claude().unwrap();
    assert_eq!(unresolved_at(&fixture.store), Some(ended));
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 164,
            held: 0
        }
    );
    assert_eq!(
        stopped(&fixture.store),
        Some(("spend_unread".into(), "main".into()))
    );
}

fn unresolved_at(store: &Store) -> Option<Millis> {
    store
        .connection
        .query_row("SELECT unresolved_at FROM spending_holds", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn a_persistent_transcript_open_error_becomes_final_at_the_first_failures_deadline() {
    let (mut fixture, _, transcript) = paid_fixture(true);
    let path = path_text(&transcript.path).unwrap();
    let first = now();
    let line = Line {
        terminal_id: TERMINAL,
        generation: 1,
        id: "main",
    };
    let retry = |store: &mut Store, at| {
        // Reload the generation's deadline each time, as the next adapter tick does.
        let mut reader = PaidReader::read(&store.connection, TERMINAL, 1)
            .unwrap()
            .unwrap();
        let tx = store.connection.transaction().unwrap();
        let final_failure = reader
            .failed_open(&tx, line, path, std::io::ErrorKind::PermissionDenied, at)
            .unwrap();
        tx.commit().unwrap();
        final_failure
    };
    assert!(!retry(&mut fixture.store, first));
    assert!(!retry(&mut fixture.store, first + 999));
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 0,
            held: 164
        }
    );
    assert_eq!(stopped(&fixture.store), None);
    assert!(retry(&mut fixture.store, first + 1_000));
    assert_eq!(
        stopped(&fixture.store),
        Some(("spend_unread".into(), "main".into()))
    );
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 164,
            held: 0
        }
    );
}

#[test]
fn a_final_snapshot_inside_the_turn_end_grace_keeps_the_line_running() {
    let (mut fixture, mut state, transcript) = paid_fixture(true);
    let observed = append(&transcript, "answer", 100, false);
    let ended = now();
    state
        .turn
        .ended(ended, TurnOutcome::Done, None, Default::default());
    state.usage_ends.insert(transcript.path.clone(), observed);
    let first = fixture
        .store
        .reconcile_observed_usage(TERMINAL, &state, false, ended)
        .unwrap();
    assert!(!first.unreadable);
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 0,
            held: 164
        }
    );
    assert_eq!(stopped(&fixture.store), None);

    let written = append(&transcript, "answer", 10_000, true);
    state.usage_ends.insert(transcript.path.clone(), written);
    let completed = fixture
        .store
        .reconcile_observed_usage(TERMINAL, &state, false, ended + 999)
        .unwrap();
    assert!(!completed.unreadable);
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 20,
            held: 328
        }
    );
    assert_eq!(stopped(&fixture.store), None);
}

#[test]
fn a_final_snapshot_after_the_turn_end_grace_is_charged_without_renewing() {
    let (mut fixture, mut state, transcript) = paid_fixture(true);
    let observed = append(&transcript, "answer", 100, false);
    let ended = now();
    state
        .turn
        .ended(ended, TurnOutcome::Done, None, Default::default());
    state.usage_ends.insert(transcript.path.clone(), observed);
    fixture
        .store
        .reconcile_observed_usage(TERMINAL, &state, false, ended)
        .unwrap();
    let expired = fixture
        .store
        .reconcile_observed_usage(TERMINAL, &state, false, ended + 1_000)
        .unwrap();
    assert!(expired.unreadable);
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 164,
            held: 0
        }
    );
    assert_eq!(
        stopped(&fixture.store),
        Some(("spend_unread".into(), "main".into()))
    );
    let unresolved_at: Millis = fixture
        .store
        .connection
        .query_row("SELECT unresolved_at FROM spending_holds", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(unresolved_at, ended);

    let written = append(&transcript, "answer", 10_000, true);
    state.usage_ends.insert(transcript.path.clone(), written);
    fixture
        .store
        .reconcile_observed_usage(TERMINAL, &state, false, ended + 1_001)
        .unwrap();
    assert_eq!(
        totals(&fixture.store),
        Totals {
            spent: 184,
            held: 0
        }
    );
}
