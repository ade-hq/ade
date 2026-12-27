//! The end of the core's store, and the word of it for the desktop window (core-ipc 1.5).

use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::Connection;

#[derive(Default)]
struct State {
    /// The ordered stop has come to its end, and whether everything it had to store is stored.
    stopped: Option<bool>,
    /// The core has the store open, whoever holds it.
    open: bool,
    failed: bool,
    told: bool,
}

/// The two halves of the word: the stop has stored everything, and the store is closed without an
/// error. They come in either order, from two threads, and the later one gives the word, once.
pub(crate) struct Closing {
    state: Mutex<State>,
    /// Tells the window. It holds the instance lock, which so outlives the connection.
    word: Box<dyn Fn() + Send + Sync>,
    trace: Box<dyn Fn(&'static str) + Send + Sync>,
}

impl Closing {
    pub(crate) fn new(
        word: impl Fn() + Send + Sync + 'static,
        trace: impl Fn(&'static str) + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Mutex::default(),
            word: Box::new(word),
            trace: Box::new(trace),
        }
    }

    fn changes(&self, change: impl FnOnce(&mut State)) {
        let stored = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            change(&mut state);
            let Some(stored) = state.stopped else {
                return;
            };
            if state.open || state.failed || std::mem::replace(&mut state.told, true) {
                return;
            }
            stored
        };
        (self.trace)("store.closed");
        if stored {
            (self.word)();
        }
    }

    /// The ordered stop is over but for the store. Only with everything `stored` the window hears it.
    pub(crate) fn stopped(&self, stored: bool) {
        self.changes(|state| state.stopped = Some(stored));
    }

    /// Whether the store has closed after the stop, without an error.
    pub(crate) fn is_over(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.told
    }
}

/// The connection of a store. Whoever drops the store last closes it here.
pub(super) struct Database {
    /// `None` only while it is dropped.
    connection: Option<Connection>,
    closing: Option<Arc<Closing>>,
}

impl Database {
    pub(super) fn new(connection: Connection) -> Self {
        Self {
            connection: Some(connection),
            closing: None,
        }
    }

    pub(super) fn closes_with(&mut self, closing: Arc<Closing>) {
        closing.changes(|state| state.open = true);
        self.closing = Some(closing);
    }
}

impl Deref for Database {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.connection.as_ref().expect("open until it is dropped")
    }
}

impl DerefMut for Database {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().expect("open until it is dropped")
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        let failed = connection.close().is_err();
        if let Some(closing) = &self.closing {
            if failed {
                (closing.trace)("store.close_failed");
            }
            closing.changes(|state| {
                state.open = false;
                state.failed |= failed;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORD: &str = "the word";

    /// What the window and the trace hear, in order.
    fn closing() -> (Arc<Closing>, Arc<Mutex<Vec<&'static str>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (word, trace) = (heard.clone(), heard.clone());
        let closing = Closing::new(
            move || word.lock().unwrap().push(WORD),
            move |step| trace.lock().unwrap().push(step),
        );
        (Arc::new(closing), heard)
    }

    fn database(closing: &Arc<Closing>) -> Database {
        let mut database = Database::new(Connection::open_in_memory().unwrap());
        database.closes_with(closing.clone());
        database
    }

    #[test]
    fn the_later_of_the_stop_and_the_last_holder_gives_the_word_once() {
        // The stop is over first: whoever drops the store last gives the word.
        let (closing, heard) = closing();
        let last = database(&closing);
        closing.stopped(true);
        assert!(heard.lock().unwrap().is_empty() && !closing.is_over());
        drop(last);
        assert_eq!(*heard.lock().unwrap(), ["store.closed", WORD]);
        assert!(closing.is_over());

        // The last holder is gone first: the stop gives it.
        let (closing, heard) = self::closing();
        drop(database(&closing));
        assert!(heard.lock().unwrap().is_empty() && !closing.is_over());
        closing.stopped(true);
        assert_eq!(*heard.lock().unwrap(), ["store.closed", WORD]);
        closing.stopped(true);
        assert_eq!(heard.lock().unwrap().len(), 2);

        // So it does where no store was ever open.
        let (closing, heard) = self::closing();
        closing.stopped(true);
        assert_eq!(*heard.lock().unwrap(), ["store.closed", WORD]);
    }

    #[test]
    fn a_failed_close_and_a_stop_without_its_proof_give_no_word() {
        for stop_first in [true, false] {
            let (closing, heard) = closing();
            let last = database(&closing);
            // A statement that nobody has finished keeps SQLite from closing.
            std::mem::forget(last.prepare("SELECT 1").unwrap());
            if stop_first {
                closing.stopped(true);
            }
            drop(last);
            if !stop_first {
                closing.stopped(true);
            }
            assert_eq!(*heard.lock().unwrap(), ["store.close_failed"]);
            assert!(!closing.is_over());

            let (closing, heard) = self::closing();
            let last = database(&closing);
            if stop_first {
                closing.stopped(false);
            }
            drop(last);
            if !stop_first {
                closing.stopped(false);
            }
            assert_eq!(*heard.lock().unwrap(), ["store.closed"]);
        }
    }
}
