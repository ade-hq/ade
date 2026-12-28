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
            "CREATE TABLE accounts (id TEXT PRIMARY KEY);
             CREATE TABLE projects (id TEXT PRIMARY KEY);
             CREATE TABLE tasks (id TEXT PRIMARY KEY);
             CREATE TABLE usage_records (
               client TEXT NOT NULL,
               session_id TEXT NOT NULL,
               record_id TEXT NOT NULL,
               counted_at INTEGER NOT NULL,
               PRIMARY KEY (client, session_id, record_id)
             );
             INSERT INTO accounts VALUES ('account');
             INSERT INTO projects VALUES ('project');
             INSERT INTO tasks VALUES ('task');",
        )
        .unwrap();
    install_v45(connection).unwrap();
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
