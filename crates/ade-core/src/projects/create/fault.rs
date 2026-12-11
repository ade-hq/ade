//! Fault-injection points of the test build (projects.md 7.2, card S5a-1b). A test names points in
//! `ADE_TEST_CREATE_FAULT`, separated by commas: `<point>=crash` (the core stops at once, as a
//! power cut would), `<point>=pause:<dir>` (the core writes `<dir>/<point>.reached` and waits, for
//! at most a minute, until `<dir>/<point>.go` exists) and `<point>=fail` (see `fails`). A build
//! without feature `test-loopback` has no points.

#[cfg(feature = "test-loopback")]
fn action(name: &str) -> Option<String> {
    let setting = std::env::var("ADE_TEST_CREATE_FAULT").ok()?;
    setting.split(',').find_map(|part| {
        let (wanted, action) = part.split_once('=')?;
        (wanted == name).then(|| action.to_owned())
    })
}

#[cfg(feature = "test-loopback")]
pub(crate) fn point(name: &str) {
    use std::time::{Duration, Instant};

    let Some(action) = action(name) else {
        return;
    };
    if action == "crash" {
        std::process::abort();
    }
    if let Some(dir) = action.strip_prefix("pause:") {
        let dir = std::path::Path::new(dir);
        let _ = std::fs::write(dir.join(format!("{name}.reached")), b"");
        let go = dir.join(format!("{name}.go"));
        let deadline = Instant::now() + Duration::from_secs(60);
        while !go.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Whether the test asked this point to fail the operation that reaches it.
#[cfg(feature = "test-loopback")]
pub(crate) fn fails(name: &str) -> bool {
    action(name).is_some_and(|action| action == "fail")
}

#[cfg(not(feature = "test-loopback"))]
pub(crate) fn point(_name: &str) {}

#[cfg(not(feature = "test-loopback"))]
pub(crate) fn fails(_name: &str) -> bool {
    false
}
