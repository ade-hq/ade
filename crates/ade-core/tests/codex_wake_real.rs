//! ADE-1223 vendor-only, on Linux. The carrier supplies a verified Codex binary
//! and runs these ignored cases in a namespace with only loopback.
#![cfg(feature = "test-loopback")]

use std::{path::Path, process::Command};

fn vendor_case(case: &str) {
    assert_eq!(ade_platform::host_os(), ade_platform::HostOs::Linux);
    assert_eq!(std::env::var("ADE_CODEX_WAKE_LOOPBACK").as_deref(), Ok("1"));
    let binary = std::env::var_os("ADE_CODEX").expect("carrier must supply its pinned Codex");
    // The fixture owns the POSIX PTY and sockets. The test driver is portable.
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex_wake.py");
    let status = Command::new("/usr/bin/python3")
        .args(["-I", "-u"])
        .arg(fixture)
        .arg(case)
        .arg(binary)
        .status()
        .expect("start the isolated vendor fixture");
    assert!(status.success(), "{case} exited with {status}");
}

#[test]
#[ignore = "ADE-1223 hosted vendor carrier only"]
fn queue_preserves_draft() {
    vendor_case("queue");
}

#[test]
#[ignore = "ADE-1223 hosted vendor carrier only"]
fn queue_races_person_submit() {
    vendor_case("queue-race");
}

#[test]
#[ignore = "ADE-1223 hosted vendor carrier only"]
fn held_stop_continues_once() {
    vendor_case("stop-mail");
}

#[test]
#[ignore = "ADE-1223 hosted vendor carrier only"]
fn held_stop_releases_on_submit() {
    vendor_case("stop-submit");
}

#[test]
#[ignore = "ADE-1223 hosted vendor carrier only"]
fn held_stop_releases_on_menu_enter() {
    vendor_case("stop-menu");
}
