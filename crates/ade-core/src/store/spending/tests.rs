use rusqlite::TransactionBehavior::Immediate;

use super::*;

fn open(path: &std::path::Path) -> Connection {
    let connection = Connection::open(path).unwrap();
    connection
        .pragma_update(None, "foreign_keys", true)
        .unwrap();
    connection
}

fn install(connection: &Connection) {
    connection
        .execute_batch(
            "CREATE TABLE accounts (id TEXT PRIMARY KEY, client TEXT NOT NULL,
               kind TEXT NOT NULL, key_binding TEXT, removed_at INTEGER);
             CREATE TABLE projects (id TEXT PRIMARY KEY);
             CREATE TABLE tasks (id TEXT PRIMARY KEY);
             CREATE TABLE usage_records (
               client TEXT NOT NULL,
               session_id TEXT NOT NULL,
               record_id TEXT NOT NULL,
               counted_at INTEGER NOT NULL,
               PRIMARY KEY (client, session_id, record_id)
             );
             INSERT INTO accounts (id, client, kind) VALUES ('account', 'claude_code', 'api_key');
             INSERT INTO projects VALUES ('project');
             INSERT INTO tasks VALUES ('task');",
        )
        .unwrap();
    install_key_spending(connection).unwrap();
}

fn cap(amount_minor: u64, period: SpendPeriod) -> AccountSpendCap {
    AccountSpendCap {
        amount_minor,
        currency: "USD".into(),
        period,
    }
}

fn hold(terminal_id: &str, created_at: Millis) -> Hold<'_> {
    Hold {
        line: Line {
            terminal_id,
            generation: 1,
            id: "main",
        },
        account_id: "account",
        key_slot: Some("slot"),
        project_id: Some("project"),
        task_id: Some("task"),
        model: "model",
        amount_minor: 164,
        created_at,
    }
}

fn reserve_one(tx: &Transaction<'_>, hold: &Hold<'_>) {
    let cap = cap(300, SpendPeriod::Month);
    assert_eq!(
        reserve(
            tx,
            hold,
            &Caps {
                account: &cap,
                project: None,
                task: None,
            },
        )
        .unwrap(),
        None
    );
}

#[test]
fn a_restore_disables_saved_limits_without_inventing_one_or_repeating_the_reset() {
    let mut connection = Connection::open_in_memory().unwrap();
    install(&connection);
    connection
        .execute_batch(
            "INSERT INTO accounts (id, client, kind)
               VALUES ('prepaid', 'codex', 'prepaid'), ('subscription', 'codex', 'subscription');
             INSERT INTO account_spending
               (account_id, revision, enabled, key_slot, limit_minor, period,
                consent_actor, consent_at, consent_revision)
               VALUES ('account', 3, 1, 'current-slot', 2000, 'month', 'owner', 1, 3);",
        )
        .unwrap();
    disable_after_restore(&mut connection, 2).unwrap();
    disable_after_restore(&mut connection, 2).unwrap();

    let mut query = connection
        .prepare(
            "SELECT account_id, revision, enabled, restored, limit_minor, period, key_slot
             FROM account_spending ORDER BY account_id",
        )
        .unwrap();
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            (
                "account".to_owned(),
                4,
                false,
                true,
                Some(2000),
                Some("month".to_owned()),
                Some("current-slot".to_owned())
            ),
            ("prepaid".to_owned(), 1, false, true, None, None, None),
        ]
    );
}

#[test]
fn a_finished_unreadable_response_is_spent_until_its_rolling_period_ends() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.sqlite");
    let mut connection = open(&path);
    install(&connection);
    let booked = hold("terminal", 40 * DAY);
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    reserve_one(&tx, &booked);
    // A reservation can be idle longer than the whole spending period.
    let last_possible_spend = booked.created_at + 31 * DAY;
    assert_eq!(
        totals(
            &tx,
            booked.account_id,
            Scope::Account,
            &SpendPeriod::Month,
            last_possible_spend
        )
        .unwrap(),
        Totals {
            spent: 0,
            held: 164
        }
    );
    mark_unresolved(&tx, booked.line, last_possible_spend).unwrap();
    tx.commit().unwrap();
    drop(connection);

    let mut connection = open(&path);
    let replay = connection.transaction_with_behavior(Immediate).unwrap();
    mark_unresolved(&replay, booked.line, last_possible_spend + DAY).unwrap();
    replay.commit().unwrap();
    let usage =
        |period, at| totals(&connection, booked.account_id, Scope::Account, &period, at).unwrap();
    assert_eq!(
        usage(SpendPeriod::Month, last_possible_spend + DAY),
        Totals {
            spent: 164,
            held: 0
        }
    );
    assert_eq!(
        usage(SpendPeriod::Day, last_possible_spend + DAY),
        Totals::default()
    );
    assert_eq!(
        usage(SpendPeriod::Month, last_possible_spend + 30 * DAY - 1),
        Totals {
            spent: 164,
            held: 0
        }
    );
    assert_eq!(
        usage(SpendPeriod::Month, last_possible_spend + 30 * DAY),
        Totals::default()
    );
}

#[test]
fn dropping_attribution_preserves_the_account_charge_and_the_live_hold() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .pragma_update(None, "foreign_keys", true)
        .unwrap();
    install(&connection);
    let booked = hold("terminal", 40 * DAY);
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    reserve_one(&tx, &booked);
    tx.execute(
        "INSERT INTO usage_records VALUES ('claude_code', 'session', 'response', ?1)",
        [booked.created_at],
    )
    .unwrap();
    book_charge(
        &tx,
        booked.line,
        &ResponseCharge {
            client: "claude_code",
            session_id: "session",
            record_id: "response",
            amount_minor: 62,
            at: booked.created_at,
        },
    )
    .unwrap();
    tx.execute_batch("DELETE FROM tasks; DELETE FROM projects;")
        .unwrap();
    tx.commit().unwrap();
    let usage = |scope| {
        totals(
            &connection,
            booked.account_id,
            scope,
            &SpendPeriod::Month,
            booked.created_at,
        )
        .unwrap()
    };
    assert_eq!(
        usage(Scope::Account),
        Totals {
            spent: 62,
            held: 164
        }
    );
    assert_eq!(usage(Scope::Project("project")), Totals::default());
    assert_eq!(usage(Scope::Task("task")), Totals::default());
    assert_eq!(
        totals(
            &connection,
            booked.account_id,
            Scope::Account,
            &SpendPeriod::Month,
            booked.created_at + 31 * DAY,
        )
        .unwrap(),
        Totals {
            spent: 0,
            held: 164
        }
    );
}

#[test]
fn released_amount_is_excluded_once_and_the_actor_and_time_stay() {
    let mut connection = Connection::open_in_memory().unwrap();
    install(&connection);
    let booked = hold("terminal", 40 * DAY);
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    reserve_one(&tx, &booked);
    let release_at = booked.created_at + 1;
    assert!(!release_unresolved(&tx, booked.line, "owner", release_at).unwrap());
    mark_unresolved(&tx, booked.line, booked.created_at).unwrap();
    assert!(release_unresolved(&tx, booked.line, "owner", release_at).unwrap());
    assert!(!release_unresolved(&tx, booked.line, "someone-else", release_at + 1).unwrap());
    tx.commit().unwrap();

    assert_eq!(
        totals(
            &connection,
            booked.account_id,
            Scope::Account,
            &SpendPeriod::Month,
            release_at
        )
        .unwrap(),
        Totals::default()
    );
    let release: (String, Millis) = connection
        .query_row(
            "SELECT released_by, released_at FROM spending_holds",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(release, ("owner".into(), release_at));
}

#[test]
fn a_second_booking_checks_room_in_the_write_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.sqlite");
    let mut first = open(&path);
    install(&first);
    let mut second = open(&path);
    let booked = hold("first", 40 * DAY);
    let competing = hold("second", booked.created_at);
    let account = cap(300, SpendPeriod::Month);
    let caps = Caps {
        account: &account,
        project: None,
        task: None,
    };
    assert_eq!(check_caps(&first, &booked, &caps).unwrap(), None);
    assert_eq!(check_caps(&second, &competing, &caps).unwrap(), None);

    let tx = first.transaction_with_behavior(Immediate).unwrap();
    assert_eq!(reserve(&tx, &booked, &caps).unwrap(), None);
    tx.commit().unwrap();
    let tx = second.transaction_with_behavior(Immediate).unwrap();
    assert_eq!(
        reserve(&tx, &competing, &caps).unwrap(),
        Some(Refusal {
            scope: Scope::Account,
            reason: Block::Held,
            limit: 300,
            needed: 164,
            totals: Totals {
                spent: 0,
                held: 164
            },
        })
    );
}

#[test]
fn upper_price_rounds_up_once_after_summing_token_categories() {
    let price = UsageMicros {
        input: 4_000_000,
        cache_write: 5_000_000,
        cache_read: 400_000,
        output: 20_000_000,
    };
    let mut tokens = AdapterTokens {
        input_tokens: 1,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        output_tokens: 1,
        reasoning_tokens: Some(1),
    };
    assert_eq!(response_cents(&tokens, &price).unwrap(), 1);
    tokens.input_tokens = 5;
    tokens.output_tokens = 499;
    assert_eq!(response_cents(&tokens, &price).unwrap(), 1);
    tokens.input_tokens += 1;
    assert_eq!(response_cents(&tokens, &price).unwrap(), 2);
    tokens.input_tokens = 3_000;
    tokens.output_tokens = 30_000;
    assert_eq!(response_cents(&tokens, &price).unwrap(), 62);
}

#[test]
fn a_later_count_only_increases_the_original_charge_after_the_hold_is_gone() {
    let files = tempfile::tempdir().unwrap();
    let path = files.path().join("spending.sqlite3");
    let mut connection = open(&path);
    install(&connection);
    let first = hold("original-terminal", 40 * DAY);
    let mut charge = ResponseCharge {
        client: "claude_code",
        session_id: "saved-session",
        record_id: "growing-answer",
        amount_minor: 62,
        at: first.created_at,
    };
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    reserve_one(&tx, &first);
    tx.execute(
        "INSERT INTO usage_records VALUES (?1, ?2, ?3, ?4)",
        params![
            charge.client,
            charge.session_id,
            charge.record_id,
            charge.at
        ],
    )
    .unwrap();
    book_charge(&tx, first.line, &charge).unwrap();
    tx.execute("DELETE FROM spending_holds", []).unwrap();
    tx.commit().unwrap();

    drop(connection);
    let mut connection = open(&path);
    let resumed = Line {
        terminal_id: "resumed-terminal",
        generation: 2,
        id: "main",
    };
    charge.at += DAY;
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    charge.amount_minor = 84;
    book_charge(&tx, resumed, &charge).expect("a higher count must amend the existing charge");
    charge.amount_minor = 77;
    book_charge(&tx, resumed, &charge).unwrap();
    tx.commit().unwrap();

    assert_eq!(
        totals(
            &connection,
            first.account_id,
            Scope::Task("task"),
            &SpendPeriod::Month,
            charge.at,
        )
        .unwrap(),
        Totals { spent: 84, held: 0 },
    );
    assert_eq!(
        totals(
            &connection,
            first.account_id,
            Scope::Project("project"),
            &SpendPeriod::Day,
            charge.at,
        )
        .unwrap(),
        Totals::default(),
        "an amended charge still expires at its original time"
    );
}

#[test]
fn unfinished_usage_keeps_the_latest_count_and_a_new_id_marks_the_hold_unresolved() {
    let files = tempfile::tempdir().unwrap();
    let path = files.path().join("spending.sqlite3");
    let mut connection = open(&path);
    install(&connection);
    let main = hold("terminal", 40 * DAY);
    let helper = Hold {
        line: Line {
            id: "helper",
            ..main.line
        },
        ..hold("terminal", main.created_at)
    };
    let started = main.created_at;
    let tokens = AdapterTokens {
        input_tokens: 3,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        output_tokens: 25,
        reasoning_tokens: None,
    };
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    reserve_one(&tx, &main);
    assert_eq!(
        reserve(
            &tx,
            &helper,
            &Caps {
                account: &cap(1000, SpendPeriod::Month),
                project: None,
                task: None,
            }
        )
        .unwrap(),
        None
    );
    assert_eq!(
        observe_response(&tx, main.line, "old", &tokens, false, started).unwrap(),
        ResponseProgress::Pending,
    );
    let later = AdapterTokens {
        output_tokens: 70,
        ..tokens.clone()
    };
    assert_eq!(
        observe_response(&tx, main.line, "old", &later, false, started + 1).unwrap(),
        ResponseProgress::Pending,
    );
    assert_eq!(
        observe_response(&tx, helper.line, "helper", &tokens, false, started + 2).unwrap(),
        ResponseProgress::Pending,
    );
    tx.commit().unwrap();
    drop(connection);

    let mut connection = open(&path);
    let snapshot: (String, String) = connection
        .query_row(
            "SELECT unfinished_id, unfinished_tokens FROM spending_holds WHERE line_id = 'main'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(snapshot.0, "old");
    assert_eq!(
        serde_json::from_str::<AdapterTokens>(&snapshot.1)
            .unwrap()
            .output_tokens,
        70,
    );
    let at = started + 2 * DAY;
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    assert_eq!(
        observe_response(&tx, main.line, "another", &tokens, true, at).unwrap(),
        ResponseProgress::Unresolved,
    );
    assert_eq!(
        observe_response(&tx, helper.line, "helper", &later, true, at).unwrap(),
        ResponseProgress::Complete,
    );
    tx.commit().unwrap();
    assert_eq!(
        totals(
            &connection,
            "account",
            Scope::Account,
            &SpendPeriod::Day,
            at
        )
        .unwrap(),
        Totals {
            spent: 164,
            held: 164
        },
    );
    assert_eq!(
        totals(
            &connection,
            "account",
            Scope::Account,
            &SpendPeriod::Day,
            at + DAY
        )
        .unwrap(),
        Totals {
            spent: 0,
            held: 164
        },
    );

    let ended = at + 3 * DAY;
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    assert_eq!(
        observe_response(&tx, helper.line, "next-helper", &tokens, false, at + DAY).unwrap(),
        ResponseProgress::Pending,
    );
    assert!(
        end_unfinished_responses(
            &tx,
            helper.line.terminal_id,
            helper.line.generation,
            ended,
            None
        )
        .unwrap()
    );
    assert!(
        !end_unfinished_responses(
            &tx,
            helper.line.terminal_id,
            helper.line.generation,
            ended + 1,
            None,
        )
        .unwrap()
    );
    tx.commit().unwrap();
    assert_eq!(
        totals(
            &connection,
            "account",
            Scope::Account,
            &SpendPeriod::Day,
            ended
        )
        .unwrap(),
        Totals {
            spent: 164,
            held: 0
        },
    );
    assert_eq!(
        totals(
            &connection,
            "account",
            Scope::Account,
            &SpendPeriod::Day,
            ended + DAY
        )
        .unwrap(),
        Totals::default(),
    );
}

#[test]
fn a_gateway_attempt_settles_once_and_reports_a_charge_above_its_hold() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .pragma_update(None, "foreign_keys", true)
        .unwrap();
    install(&connection);
    let attempt = hold("gateway-terminal", 40 * DAY);
    let charge = ResponseCharge {
        client: "claude_code",
        session_id: "session",
        record_id: "gateway-response",
        amount_minor: 178,
        at: attempt.created_at + 10,
    };
    {
        let tx = connection.transaction_with_behavior(Immediate).unwrap();
        reserve_one(&tx, &attempt);
        tx.commit().unwrap();
    }
    let counted = |connection: &Connection| {
        totals(
            connection,
            attempt.account_id,
            Scope::Account,
            &SpendPeriod::Month,
            charge.at,
        )
        .unwrap()
    };
    assert_eq!(
        counted(&connection),
        Totals {
            spent: 0,
            held: 164
        }
    );

    // The real usage row is committed with the same transaction as settlement.
    // A failed FK write must never free the money before the usage row exists.
    {
        let tx = connection.transaction_with_behavior(Immediate).unwrap();
        assert!(settle_gateway_attempt(&tx, attempt.line, &charge).is_err());
        tx.rollback().unwrap();
    }
    assert_eq!(
        counted(&connection),
        Totals {
            spent: 0,
            held: 164
        }
    );
    {
        let tx = connection.transaction_with_behavior(Immediate).unwrap();
        tx.execute(
            "INSERT INTO usage_records VALUES (?1, ?2, ?3, ?4)",
            params![
                charge.client,
                charge.session_id,
                charge.record_id,
                charge.at
            ],
        )
        .unwrap();
        assert_eq!(
            settle_gateway_attempt(&tx, attempt.line, &charge).unwrap(),
            Some(164)
        );
        tx.commit().unwrap();
    }
    assert_eq!(
        counted(&connection),
        Totals {
            spent: 178,
            held: 0
        }
    );
    let tx = connection.transaction_with_behavior(Immediate).unwrap();
    assert_eq!(
        settle_gateway_attempt(&tx, attempt.line, &charge).unwrap(),
        None
    );
    tx.commit().unwrap();
    assert_eq!(
        counted(&connection),
        Totals {
            spent: 178,
            held: 0
        }
    );
}
