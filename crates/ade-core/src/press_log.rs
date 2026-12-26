//! Probe of ADE-908, never merged: when a person's press comes to each step of its way.

use std::sync::Mutex;
use std::time::Instant;

pub(crate) const PRESS: &str = "control.approval.decide";
static LOG: Mutex<Vec<(Instant, &str)>> = Mutex::new(Vec::new());

pub(crate) fn stamp(step: &'static str) {
    LOG.lock().unwrap().push((Instant::now(), step));
}

#[cfg(test)]
pub(crate) fn steps() -> Vec<(Instant, &'static str)> {
    LOG.lock().unwrap().clone()
}

/// The processor time of the calling thread in microseconds.
#[cfg(all(test, unix))]
pub(crate) fn cpu() -> i64 {
    #[repr(C)]
    struct Time {
        seconds: i64,
        nanos: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: std::ffi::c_int, time: *mut Time) -> std::ffi::c_int;
    }
    let clock = if cfg!(target_os = "linux") { 3 } else { 16 };
    let mut time = Time {
        seconds: 0,
        nanos: 0,
    };
    // SAFETY: the clock of this thread and one output of its size.
    unsafe { clock_gettime(clock, &mut time) };
    time.seconds * 1_000_000 + time.nanos / 1000
}
