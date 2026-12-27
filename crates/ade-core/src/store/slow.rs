//! The log's word on a slow store (logging.md 3.3). Every commit waits for the disk under the one
//! lock of the store, so a slow one holds up whatever else needs the store.

use std::{
    collections::HashSet,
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

/// The tables of the store, the only words of a statement that go into the log beside its kind.
type Tables = HashSet<String>;

/// Watches one connection. The statements come to it as text with placeholders, and only their
/// kind and table go into the log.
#[derive(Clone, Default)]
pub(super) struct Clock(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    tables: Tables,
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
        let tables = connection
            .prepare(
                "SELECT name FROM sqlite_schema WHERE type = 'table'
                 UNION ALL SELECT name FROM sqlite_temp_schema WHERE type = 'table'",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        self.0.lock().expect("store clock poisoned").tables = tables;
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
        let op = named(&state.last, &state.tables).unwrap_or_default();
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
        } else if let Some(write) = written(sql, &self.tables) {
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
        let is = |word: &str| first_word(sql).eq_ignore_ascii_case(word);
        let rolls_back = is("ROLLBACK");
        if rolls_back || is("COMMIT") || is("END") {
            self.in_transaction = false;
        } else if self.in_transaction || written(sql, &self.tables).is_none() {
            return None;
        }
        let began = self.began.take()?;
        let op = std::mem::take(&mut self.writes).join(", ");
        // A transaction that only reads, or that commits nothing, holds nobody up at the disk.
        if rolls_back || op.is_empty() {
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
fn written(sql: &str, tables: &Tables) -> Option<String> {
    let mut words = sql.split_whitespace();
    if first_word(sql).eq_ignore_ascii_case("WITH") {
        // The write comes after what it reads, where a word can be text too. One counts only
        // before a table.
        while let Some(word) = words.next() {
            if let Some((kind, Some(table))) = write_of(word, words.clone(), tables) {
                return Some(format!("{kind} {table}"));
            }
        }
        return None;
    }
    let (kind, table) = write_of(words.next()?, words, tables)?;
    Some(format!("{kind} {}", table.unwrap_or("?")))
}

/// The write that begins with this word, and its table.
fn write_of<'a>(
    word: &str,
    mut words: impl Iterator<Item = &'a str>,
    tables: &'a Tables,
) -> Option<(String, Option<&'a str>)> {
    let kind = word.to_ascii_lowercase();
    if !matches!(kind.as_str(), "insert" | "replace" | "update" | "delete") {
        return None;
    }
    let is =
        |word: Option<&str>, one: &str| word.is_some_and(|word| word.eq_ignore_ascii_case(one));
    let mut table = words.next();
    // UPDATE OR IGNORE roles
    if is(table, "OR") {
        table = words.nth(1);
    }
    if is(table, "INTO") || is(table, "FROM") {
        table = words.next();
    }
    Some((kind, table_of(table, tables)))
}

/// The same for any statement: one that reads is named by the first table it reads from.
fn named(sql: &str, tables: &Tables) -> Option<String> {
    written(sql, tables).or_else(|| {
        let first = first_word(sql).to_ascii_uppercase();
        match first.as_str() {
            "" => None,
            "SELECT" | "WITH" => {
                let table = after(sql.split_whitespace(), "FROM");
                Some(format!("read {}", table_of(table, tables).unwrap_or("?")))
            }
            _ => Some(first.to_ascii_lowercase()),
        }
    })
}

fn after<'a>(mut words: impl Iterator<Item = &'a str>, word: &str) -> Option<&'a str> {
    words.find(|one| one.eq_ignore_ascii_case(word))?;
    words.next()
}

/// Only a table that the store has: the word can come out of a text or a comment, and nothing of
/// those gets into the log.
fn table_of<'a>(word: Option<&str>, tables: &'a Tables) -> Option<&'a str> {
    let word = word?.trim_start_matches(['"', '`', '[']);
    let end = word.find(|letter: char| !letter.is_ascii_alphanumeric() && letter != '_');
    tables
        .get(&word[..end.unwrap_or(word.len())])
        .map(String::as_str)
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

    fn tables() -> Tables {
        [
            "messages",
            "recovery_drains",
            "roles",
            "task_events",
            "tasks",
            "usage_buckets",
        ]
        .map(String::from)
        .into()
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

    /// Event: a transaction waits for another program for more than a second, and is then dropped.
    /// It has written nothing. The same one with its commit is told.
    #[test]
    fn a_transaction_that_is_rolled_back_is_no_slow_write() {
        let fixture = Fixture::new();
        let shared = fixture.service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        for commits in [false, true] {
            hold(&mut store);
            let log = log_of(|| {
                let transaction = store.connection.unchecked_transaction().unwrap();
                write(&store, "value");
                if commits {
                    transaction.commit().unwrap();
                }
            });
            assert_eq!(log.contains("store write slow"), commits, "{log}");
            assert!(!log.contains("unsaid=1"), "{log}");
        }
    }

    /// Event: a slow statement whose text and comment hold the words of a write.
    #[test]
    fn a_word_of_a_text_or_a_comment_is_not_in_the_log() {
        let fixture = Fixture::new();
        let shared = fixture.service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        hold(&mut store);
        let log = log_of(|| {
            let update = "WITH one AS (SELECT ' UPDATE marker ' AS text /* DELETE FROM marker */)
                          UPDATE \"window_close\" SET restore_list = (SELECT text FROM one)";
            store.connection.execute(update, []).unwrap();
        });
        assert!(log.contains("op=update window_close ms="), "{log}");
        assert!(!log.contains("marker"), "{log}");
        for (sql, name) in [
            (
                "WITH a AS (SELECT ' UPDATE marker ') SELECT * FROM a",
                "read ?",
            ),
            ("SELECT ' FROM marker ' FROM roles", "read ?"),
            ("/* UPDATE marker */ SELECT 1", ""),
            ("DELETE /* marker */ FROM roles", "delete ?"),
            ("INSERT INTO marker VALUES (1)", "insert ?"),
        ] {
            assert_eq!(named(sql, &tables()).unwrap_or_default(), name, "{sql}");
        }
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
        let mut state = State {
            tables: tables(),
            ..State::default()
        };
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
            (
                "with a as (select 1) insert or ignore into tasks select * from a",
                "insert tasks",
            ),
            ("UPDATE \"roles\" SET title = ?1", "update roles"),
            ("DELETE FROM [roles]", "delete roles"),
            ("SELECT 'text' FROM (SELECT 1)", "read ?"),
            ("PRAGMA user_version", "pragma"),
            ("DELETE", "delete ?"),
        ] {
            assert_eq!(named(sql, &tables()).as_deref(), Some(name), "{sql}");
        }
        assert_eq!(named("", &tables()), None);
        assert_eq!(written("SELECT * FROM roles", &tables()), None);
    }
}
