//! The log's word on a slow store (logging.md 3.3). Every commit waits for the disk under the one
//! lock of the store, so a slow one holds up whatever else needs the store.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rusqlite::{
    Connection,
    trace::{TraceEvent, TraceEventCodes},
};

const SLOW: Duration = Duration::from_secs(1);
/// Between two lines, whatever they tell of.
const QUIET: Duration = Duration::from_secs(60);
/// A transaction names no more of its writes.
const NAMED: usize = 6;

/// Watches one connection. The statements come to it as text with placeholders, and only their
/// kind and table go into the log.
#[derive(Clone, Default)]
pub(super) struct Clock(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    /// The write that runs, or the transaction around it.
    began: Option<Instant>,
    in_transaction: bool,
    writes: Vec<String>,
    /// The statement that ran last, which names who had the lock before.
    last: String,
    told: Option<Instant>,
    /// Slow ones since the last line that got no line of their own.
    unsaid: u32,
}

impl Clock {
    pub(super) fn watch(&self, connection: &mut Connection) -> rusqlite::Result<()> {
        let state = self.0.clone();
        connection.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
            Some(move |event: TraceEvent<'_>| {
                let mut state = state.lock().expect("store clock poisoned");
                match event {
                    TraceEvent::Stmt(_, sql) => state.begins(sql, Instant::now()),
                    TraceEvent::Profile(statement, _) => {
                        if let Some(slow) = state.ends(&statement.sql(), Instant::now()) {
                            tracing::warn!(op = %slow.op, ms = slow.ms, unsaid = slow.unsaid,
                                "store write slow");
                        }
                    }
                    _ => {}
                }
            }),
        )
    }

    /// Told by whoever has just got the store's lock.
    pub(super) fn waited(&self, waited: Duration) {
        let mut state = self.0.lock().expect("store clock poisoned");
        let op = named(&state.last).unwrap_or_default();
        if let Some(slow) = state.slow(op, waited, Instant::now()) {
            tracing::warn!(op = %slow.op, ms = slow.ms, unsaid = slow.unsaid, "store wait slow");
        }
    }
}

struct Slow {
    op: String,
    ms: u128,
    unsaid: u32,
}

impl State {
    fn begins(&mut self, sql: &str, at: Instant) {
        // What a trigger does belongs to its statement.
        if sql.starts_with("--") {
            return;
        }
        self.last.clear();
        self.last.push_str(sql);
        if first_word(sql).eq_ignore_ascii_case("BEGIN") {
            self.began = Some(at);
            self.in_transaction = true;
            self.writes.clear();
        } else if let Some(write) = written(sql) {
            if !self.in_transaction {
                self.began = Some(at);
                self.writes.clear();
            }
            if self.writes.len() < NAMED && !self.writes.contains(&write) {
                self.writes.push(write);
            }
        }
    }

    fn ends(&mut self, sql: &str, at: Instant) -> Option<Slow> {
        let closes = ["COMMIT", "END", "ROLLBACK"]
            .iter()
            .any(|word| first_word(sql).eq_ignore_ascii_case(word));
        if closes {
            self.in_transaction = false;
        } else if self.in_transaction || written(sql).is_none() {
            return None;
        }
        let began = self.began.take()?;
        let op = std::mem::take(&mut self.writes).join(", ");
        // A transaction that only reads holds nobody up at the disk.
        if op.is_empty() {
            return None;
        }
        self.slow(op, at.saturating_duration_since(began), at)
    }

    fn slow(&mut self, op: String, took: Duration, at: Instant) -> Option<Slow> {
        if took < SLOW {
            return None;
        }
        if (self.told).is_some_and(|told| at.saturating_duration_since(told) < QUIET) {
            self.unsaid = self.unsaid.saturating_add(1);
            return None;
        }
        self.told = Some(at);
        Some(Slow {
            op,
            ms: took.as_millis(),
            unsaid: std::mem::take(&mut self.unsaid),
        })
    }
}

fn first_word(sql: &str) -> &str {
    let sql = sql.trim_start();
    let end = sql.find(|letter: char| !letter.is_ascii_alphabetic());
    &sql[..end.unwrap_or(sql.len())]
}

/// `update roles` and the like, for a statement that writes.
fn written(sql: &str) -> Option<String> {
    let first = first_word(sql).to_ascii_uppercase();
    let writes = |word: &str| matches!(word, "INSERT" | "REPLACE" | "UPDATE" | "DELETE");
    let mut words = sql.split_whitespace();
    let kind = if first == "WITH" {
        words.find(|word| writes(word))?
    } else if writes(&first) {
        words.next()?
    } else {
        return None;
    };
    let table = match kind.to_ascii_uppercase().as_str() {
        "INSERT" | "REPLACE" => after(words, "INTO"),
        "DELETE" => after(words, "FROM"),
        // UPDATE OR IGNORE roles
        _ => match words.next() {
            Some(word) if word.eq_ignore_ascii_case("OR") => words.nth(1),
            word => word,
        },
    };
    Some(format!("{} {}", kind.to_ascii_lowercase(), table_of(table)))
}

/// The same for any statement: one that reads is named by the first table it reads from.
fn named(sql: &str) -> Option<String> {
    written(sql).or_else(|| {
        let first = first_word(sql).to_ascii_uppercase();
        match first.as_str() {
            "" => None,
            "SELECT" | "WITH" => {
                let table = after(sql.split_whitespace(), "FROM");
                Some(format!("read {}", table_of(table)))
            }
            _ => Some(first.to_ascii_lowercase()),
        }
    })
}

fn after<'a>(mut words: impl Iterator<Item = &'a str>, word: &str) -> Option<&'a str> {
    words.find(|one| one.eq_ignore_ascii_case(word))?;
    words.next()
}

/// Only what a table's name can hold, so that nothing else of a statement gets into the log.
fn table_of(word: Option<&str>) -> &str {
    let word = word.unwrap_or_default();
    let end = word.find(|letter: char| !letter.is_ascii_alphanumeric() && letter != '_');
    match &word[..end.unwrap_or(word.len())] {
        "" => "?",
        table => table,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{store::Store, usage::fixture::Fixture};

    fn log_of(run: impl FnOnce()) -> String {
        let file = tempfile::NamedTempFile::new().unwrap();
        let writer = file.reopen().unwrap();
        let level = tracing::level_filters::LevelFilter::WARN;
        let subscriber = crate::log::subscriber(level, move || writer.try_clone().unwrap());
        tracing::subscriber::with_default(subscriber, run);
        std::fs::read_to_string(file.path()).unwrap()
    }

    fn write(store: &Store, value: &str) {
        let update = "UPDATE window_close SET restore_list = ?1
                      WHERE singleton = 1 AND behavior <> 'slow-key'";
        store.connection.execute(update, [value]).unwrap();
    }

    /// The next write waits a little more than a second for another program.
    fn hold(store: &mut Store) {
        let held = Connection::open(store.status().unwrap().path).unwrap();
        held.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let mut held = Some(held);
        let waits = move |_: i32| {
            std::thread::sleep(SLOW + Duration::from_millis(50));
            held.take().is_some()
        };
        store.connection.busy_handler(Some(waits)).unwrap();
    }

    /// Event: the disk, or another program at the file, holds a write up. SQLite asks whether to
    /// wait, and gets its answer after more than a second.
    #[test]
    fn a_slow_write_is_told_once_a_minute_by_its_name_and_without_a_value() {
        let fixture = Fixture::new();
        let shared = fixture.service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let quick = log_of(|| write(&store, "quick-value"));
        assert_eq!(quick, "");

        hold(&mut store);
        let log = log_of(|| write(&store, "slow-value"));
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("store write slow"), "{log}");
        assert!(log.contains("op=update window_close ms="), "{log}");
        assert!(log.contains("unsaid=0"), "{log}");
        for hidden in ["slow-key", "slow-value", "sqlite3"] {
            assert!(!log.contains(hidden), "{hidden}: {log}");
        }

        // In the same minute: no second line, also in a transaction.
        hold(&mut store);
        let log = log_of(|| {
            let transaction = store.connection.unchecked_transaction().unwrap();
            write(&store, "again");
            transaction.commit().unwrap();
        });
        assert_eq!(log, "");
        assert_eq!(store.slow.0.lock().unwrap().unsaid, 1);
    }

    /// Event: somebody works on files while it has the store. No write is slow, and all wait.
    #[test]
    fn a_long_wait_for_the_store_is_told_with_what_ran_before_it() {
        let fixture = Fixture::new();
        let service = Arc::new(fixture.service);
        let shared = service.store_handle().unwrap();
        let (holds, held) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let store = shared.lock().unwrap();
            let read = "SELECT count(*) FROM projects WHERE name <> 'hidden-name'";
            store
                .connection
                .query_row(read, [], |row| row.get::<_, i64>(0))
                .unwrap();
            holds.send(()).unwrap();
            std::thread::sleep(2 * SLOW);
        });
        held.recv().unwrap();
        let log = log_of(|| service.mail_tick());
        holder.join().unwrap();
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("store wait slow"), "{log}");
        assert!(log.contains("op=read projects ms="), "{log}");
        assert!(!log.contains("hidden-name"), "{log}");
        assert_eq!(log_of(|| service.mail_tick()), "");
    }

    #[test]
    fn a_line_after_the_minute_counts_the_slow_ones_that_got_none() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut state = State::default();
        let mut run = |from: u64, to: u64| {
            state.begins("BEGIN IMMEDIATE", at(from));
            state.begins("SELECT id FROM roles", at(from));
            assert!(state.ends("SELECT id FROM roles", at(from)).is_none());
            state.begins("UPDATE roles SET title = ?1", at(from));
            assert!(state.ends("UPDATE roles SET title = ?1", at(to)).is_none());
            state.begins("-- UPDATE messages SET read = 1", at(to));
            state.begins("DELETE FROM recovery_drains", at(to));
            assert!(state.ends("DELETE FROM recovery_drains", at(to)).is_none());
            state.begins("COMMIT", at(to));
            state
                .ends("COMMIT", at(to))
                .map(|slow| (slow.op, slow.ms, slow.unsaid))
        };
        let op = || "update roles, delete recovery_drains".to_owned();
        assert_eq!(run(0, 999), None);
        assert_eq!(run(1_000, 2_000), Some((op(), 1_000, 0)));
        assert_eq!(run(3_000, 5_000), None);
        assert_eq!(run(6_000, 61_999), None);
        assert_eq!(run(62_000, 64_000), Some((op(), 2_000, 2)));
    }

    #[test]
    fn a_statement_is_named_by_its_kind_and_table_alone() {
        for (sql, name) in [
            ("INSERT INTO tasks(id) VALUES ('x')", "insert tasks"),
            (
                "INSERT OR IGNORE INTO task_events (id)",
                "insert task_events",
            ),
            ("\n  UPDATE roles\n SET title = 'x'", "update roles"),
            ("UPDATE OR IGNORE roles SET title = ?1", "update roles"),
            (
                "DELETE FROM usage_buckets WHERE hour < 5",
                "delete usage_buckets",
            ),
            (
                "WITH a AS (SELECT 1) UPDATE messages SET x = 1",
                "update messages",
            ),
            (
                "WITH a AS (SELECT 1 FROM roles) SELECT * FROM a",
                "read roles",
            ),
            ("SELECT 'text' FROM (SELECT 1)", "read ?"),
            ("PRAGMA user_version", "pragma"),
            ("DELETE", "delete ?"),
        ] {
            assert_eq!(named(sql).as_deref(), Some(name), "{sql}");
        }
        assert_eq!(named(""), None);
        assert_eq!(written("SELECT * FROM roles"), None);
    }
}
