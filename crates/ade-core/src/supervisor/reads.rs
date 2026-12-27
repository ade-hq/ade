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
        {
            let reader = self.reads.0.lock().expect("reader poisoned");
            if let Some(store) = reader.as_ref() {
                match store.view() {
                    Ok(view) => {
                        let result = read(store);
                        drop(view);
                        *at = Some(before);
                        drop(reader);
                        #[cfg(test)]
                        self.pty.pass_read();
                        return result;
                    }
                    Err(_) => self.trace("store.reader_unavailable"),
                }
            }
        }
        let store = self.store_handle().ok_or_else(crate::ipc::internal)?;
        let store = store.lock().expect("store poisoned");
        read(&store)
    }
}
