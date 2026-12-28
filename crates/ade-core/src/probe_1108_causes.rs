//! Disposable ADE-1108 diagnostics for the synthetic test fixtures.
use std::{fmt, panic::Location, sync::Mutex};

static SEQUENCE: Mutex<u64> = Mutex::new(0);

pub(crate) fn record(event: &str, detail: fmt::Arguments<'_>) -> u64 {
    let mut sequence = SEQUENCE.lock().unwrap();
    *sequence += 1;
    eprintln!(
        "ADE1108_CAUSES seq={} at={} event={event} {detail}",
        *sequence,
        crate::supervisor::now(),
    );
    *sequence
}

pub(crate) struct Owner(&'static str, u64);

#[track_caller]
pub(crate) fn owner(name: &'static str) -> Owner {
    let location = Location::caller();
    Owner(
        name,
        record("owner.begin", format_args!("{name} site={location}")),
    )
}

impl Drop for Owner {
    fn drop(&mut self) {
        record("owner.end", format_args!("{} began={}", self.0, self.1));
    }
}
