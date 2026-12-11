//! Fault-injection points of the test build (projects.md 7.2, card S5a-1b). A test names one point
//! in `ADE_TEST_CREATE_FAULT` as `<point>=crash` (the core stops at once, as a power cut would) or
//! `<point>=pause:<dir>` (the core writes `<dir>/<point>.reached` and waits, for at most a minute,
//! until `<dir>/<point>.go` exists). A build without feature `test-loopback` has no points.

#[cfg(feature = "test-loopback")]
pub(crate) fn point(name: &str) {
    use std::time::{Duration, Instant};

    let Ok(setting) = std::env::var("ADE_TEST_CREATE_FAULT") else {
        return;
    };
    let Some((wanted, action)) = setting.split_once('=') else {
        return;
    };
    if wanted != name {
        return;
    }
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

#[cfg(not(feature = "test-loopback"))]
pub(crate) fn point(_name: &str) {}
