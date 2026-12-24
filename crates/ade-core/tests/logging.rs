// The core's log (logging.md, ADE-40): a terminal's spawn and exit reach it without the
// terminal's environment values, and the HTTP client crates stay at `warn` at every level.

mod service_helpers;
use service_helpers::Core;

use std::{
    fs,
    io::{self, Write},
    sync::{Arc, Mutex},
};

use ade_platform::fake::{FakeConfig, platform, set_unix_mode};
use serde_json::json;
use tracing::level_filters::LevelFilter;
use uuid::Uuid;

/// The log lines written so far.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_terminal_spawn_and_exit_are_logged_without_its_environment_values() {
    // The only global subscriber of this test binary: the PTY reader logs the exit on its own
    // thread.
    let log = Capture::default();
    let writer = log.clone();
    let subscriber = ade_core::log::subscriber(LevelFilter::INFO, move || writer.clone());
    tracing::subscriber::set_global_default(subscriber)
        .expect("the only global subscriber of this binary");

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let (platform, machine) = platform(FakeConfig::new(&root)).unwrap();
    let program = root.join("bin/logged-shell");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(&program, "").unwrap();
    set_unix_mode(&program, 0o755);
    machine.register_program(
        &program,
        Arc::new(|context, _| {
            let _ = context.write_out(b"ready\r\n");
            context.exit(3);
        }),
    );
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let secret = format!("logged-secret-{}", Uuid::now_v7().simple());

    let mut core = Core::start(platform, machine.another_instance());
    let mut events = core.connect();
    core.greet(&mut *events);
    core.wait_initialized(&mut *events);
    let subscribed = core.request(
        &mut *events,
        2,
        "events.subscribe",
        json!({"topics": ["terminals"], "snapshot": true}),
    );
    assert_eq!(subscribed["ok"], true, "{subscribed}");

    let mut control = core.connect();
    core.greet(&mut *control);
    core.write(
        &mut *control,
        &json!({"t": "req", "id": 3, "op": "terminal.create", "op_id": Uuid::now_v7(), "args": {
            "cwd": {"kind": "path", "path": work},
            "shell": {"program": program, "args": []},
            "env": [{"name": "LOGGED_VALUE", "value": secret}],
        }}),
    );
    let created = core.read(&mut *control);
    assert_eq!(created["ok"], true, "{created}");
    let terminal = created["result"]["terminal"]["id"].as_str().unwrap();
    assert!(
        (0..16).any(|_| {
            let event = core.read(&mut *events);
            event["name"] == "terminal.exited" && event["data"]["terminal_id"] == terminal
        }),
        "the terminal did not exit"
    );
    core.stop(&mut *control);

    let text = log.text();
    let spawned = line_of(&text, "terminal spawned", terminal);
    assert!(spawned.contains(" INFO "), "{spawned}");
    assert!(spawned.contains("generation=1"), "{spawned}");
    let exited = line_of(&text, "terminal exited", terminal);
    assert!(exited.contains(" INFO "), "{exited}");
    assert!(exited.contains(r#""code":3"#), "{exited}");
    assert!(exited.contains("reason=exited"), "{exited}");
    assert!(
        !text.contains(&secret),
        "an environment value reached the log:\n{text}"
    );
}

/// The first line of `text` that holds both `message` and `terminal`.
fn line_of(text: &str, message: &str, terminal: &str) -> String {
    for line in text.lines() {
        if line.contains(message) && line.contains(terminal) {
            return line.to_owned();
        }
    }
    panic!("no `{message}` line for {terminal} in:\n{text}");
}

#[test]
fn the_http_client_crates_stay_at_warn_at_every_level() {
    for level in [
        LevelFilter::TRACE,
        LevelFilter::DEBUG,
        LevelFilter::INFO,
        LevelFilter::WARN,
    ] {
        let log = Capture::default();
        let writer = log.clone();
        let subscriber = ade_core::log::subscriber(level, move || writer.clone());
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target: "reqwest::connect", "quiet reqwest debug");
            tracing::info!(target: "reqwest::async_impl::client", "quiet reqwest info");
            tracing::trace!(target: "hyper::proto::h1", "quiet hyper trace");
            tracing::debug!(target: "hyper_util::client::legacy", "quiet hyper_util debug");
            tracing::debug!(target: "h2::codec", "quiet h2 debug");
            tracing::info!(target: "h2::proto::connection", "quiet h2 info");
            tracing::warn!(target: "reqwest::connect", "loud reqwest warning");
            tracing::warn!(target: "h2::proto::connection", "loud h2 warning");
            tracing::debug!(target: "ade_core::pty", "core debug");
        });
        let text = log.text();
        assert!(!text.contains("quiet"), "at {level}:\n{text}");
        assert!(text.contains("loud reqwest warning"), "at {level}:\n{text}");
        assert!(text.contains("loud h2 warning"), "at {level}:\n{text}");
        assert_eq!(
            text.contains("core debug"),
            level == LevelFilter::TRACE || level == LevelFilter::DEBUG,
            "at {level}:\n{text}"
        );
    }
    assert_eq!(
        ade_core::log::parse_level(" Debug "),
        Some(LevelFilter::DEBUG)
    );
    assert_eq!(ade_core::log::parse_level("verbose"), None);
}
