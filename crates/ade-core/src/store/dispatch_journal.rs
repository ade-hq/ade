//! Store errors translated by the queue's synchronous pass, including its shared call paths.

use std::{cell::Cell, panic::Location};

use super::StoreError;
use crate::wire::common::{Error, ErrorCode};

thread_local! {
    static QUEUED_PASS: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct QueuedPass(bool);

pub(crate) fn queued_pass() -> QueuedPass {
    QueuedPass(QUEUED_PASS.replace(true))
}

impl Drop for QueuedPass {
    fn drop(&mut self) {
        QUEUED_PASS.set(self.0);
    }
}

macro_rules! at {
    () => {
        |error| $crate::store::dispatch_journal::at_site(error, module_path!(), line!())
    };
}
pub(crate) use at;

#[track_caller]
pub(crate) fn internal(cause: StoreError) -> Error<ErrorCode> {
    let site = Location::caller();
    let file = site.file().rsplit(['/', '\\']).next().unwrap_or("store");
    at_site(cause, file, site.line())
}

pub(crate) fn at_site(cause: StoreError, site: &str, line: u32) -> Error<ErrorCode> {
    let error = crate::ipc::internal();
    if QUEUED_PASS.get() {
        let (kind, text) = safe_error(&cause);
        let incident = error.details["incident"].as_str().expect("incident id");
        let message = format!(
            "queued dispatch store failure incident={incident} op=task.dispatch site={site}:{line} kind={kind} error={text}"
        );
        #[cfg(not(test))]
        tracing::warn!("{message}");
        #[cfg(test)]
        eprintln!("{message}");
    }
    error
}

// Library diagnostics can contain SQL, file paths, or values from rows. Only
// standardized codes and fixed descriptions cross into the journal.
fn safe_error(error: &StoreError) -> (&'static str, String) {
    use StoreError::*;
    let (kind, text) = match error {
        Open { cause, .. } => {
            let (kind, text) = safe_error(cause);
            return ("open", format!("could not open the store ({kind}: {text})"));
        }
        Sqlite(error) => {
            let text = error.sqlite_error().map_or_else(
                || "could not read or write SQLite data".into(),
                |error| {
                    format!(
                        "{} ({})",
                        rusqlite::ffi::code_to_str(error.extended_code),
                        error.extended_code
                    )
                },
            );
            return ("sqlite", text);
        }
        Io(error) => {
            let kind = error.kind();
            let text = error
                .raw_os_error()
                .map_or_else(|| kind.to_string(), |code| format!("{kind} ({code})"));
            return ("io", text);
        }
        Json(error) => {
            return (
                "json",
                format!(
                    "{:?} at {}:{}",
                    error.classify(),
                    error.line(),
                    error.column()
                ),
            );
        }
        Platform(error) => return ("platform", error.code().into()),
        NotImplemented(_) => ("not_implemented", "store operation is not implemented"),
        InvalidData(_) => ("invalid_data", "stored data is invalid"),
        CreationProjectChanged { .. } => ("project_changed", "the project moved or was removed"),
        InvalidOperationId => ("invalid_operation_id", "operation id must be a UUIDv7"),
        OperationNotRunning(_) => ("operation_not_running", "operation is not running"),
        AccountPlanConflict { .. } => ("account_plan_conflict", "account plan changed"),
        AccountPlanEmpty => (
            "account_plan_empty",
            "account plan has no registered accounts",
        ),
        ManagedAccountPlan => (
            "managed_account_plan",
            "legacy write to a managed account plan",
        ),
    };
    (kind, text.into())
}
