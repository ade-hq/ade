//! Reads of stored rows beside the store's lock (docs/contracts/core-ipc.md 7.2).
use std::sync::Mutex;

use super::Service;
use crate::{
    store::Store,
    wire::common::{Error, ErrorCode, Seq},
};

/// The store's second connection; `None` until the store is open and once it closes.
#[derive(Default)]
pub(crate) struct Reads(Mutex<Option<Store>>);

impl Service {
    /// Without a reader the reads go over the store's own connection, as before.
    pub(super) fn open_reader(&self, store: &Store) {
        match store.reader() {
            Ok(reader) => *self.reads.0.lock().expect("reader poisoned") = Some(reader),
            Err(_) => self.trace("store.reader_failed"),
        }
    }

    /// Before the store closes: only the last connection cleans the WAL file up.
    pub(super) fn close_reader(&self) {
        self.reads.0.lock().expect("reader poisoned").take();
    }

    /// Reads rows that decide nothing, without the store's lock. `at` becomes the number of the last
    /// event before the read, which the answer carries: whatever came during it has a higher one.
    pub(crate) fn read_rows<T>(
        &self,
        at: &mut Option<Seq>,
        read: impl FnOnce(&Store) -> Result<T, Error<ErrorCode>>,
    ) -> Result<T, Error<ErrorCode>> {
        let before = self.hub.head();
        match self.over_reader(read) {
            Ok(result) => {
                *at = Some(before);
                #[cfg(test)]
                self.pty.pass_read();
                result
            }
            Err(read) => {
                let store = self.store_handle().ok_or_else(crate::ipc::internal)?;
                let store = store.lock().expect("store poisoned");
                read(&store)
            }
        }
    }

    /// `Err` gives the read back: there is no reader, or it gets no view.
    fn over_reader<T, R: FnOnce(&Store) -> T>(&self, read: R) -> Result<T, R> {
        let reader = self.reads.0.lock().expect("reader poisoned");
        let Some(store) = reader.as_ref() else {
            return Err(read);
        };
        let Ok(view) = store.view() else {
            self.trace("store.reader_unavailable");
            return Err(read);
        };
        let result = read(store);
        drop(view);
        Ok(result)
    }
}
