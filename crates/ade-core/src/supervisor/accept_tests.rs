//! What the core does when the local endpoint cannot take a connection (platform.md 2.2).

use std::collections::VecDeque;

use ade_platform::{BoxFuture, EndpointAddress, HostOs, LocalIpc, Stopped, TraceEvent, host_os};

use super::*;

/// The system's answers of one kind, by their numbers on this system.
struct Codes {
    /// The limit of open descriptors.
    limit: i32,
    /// Another error that passes: an aborted connection, or on Windows no system resources.
    aborted: i32,
    /// The listener itself is broken: a wrong descriptor or handle.
    broken: i32,
}

fn codes() -> Codes {
    let (limit, aborted, broken) = match host_os() {
        HostOs::Linux => (24, 103, 9),
        HostOs::Macos => (24, 53, 9),
        HostOs::Windows => (4, 1450, 6),
    };
    Codes {
        limit,
        aborted,
        broken,
    }
}

/// The errors `accept` answers before it asks the fake endpoint: each once, or the first for ever.
#[derive(Clone)]
struct Answers {
    codes: Arc<Mutex<VecDeque<i32>>>,
    for_ever: bool,
}

impl Answers {
    fn new(codes: &[i32], for_ever: bool) -> Self {
        Self {
            codes: Arc::new(Mutex::new(codes.iter().copied().collect())),
            for_ever,
        }
    }

    fn next(&self) -> Option<PlatformError> {
        let mut codes = self.codes.lock().unwrap();
        let code = if self.for_ever {
            codes.front().copied()
        } else {
            codes.pop_front()
        };
        code.map(|code| PlatformError::Io {
            op: "accept a test connection",
            source: std::io::Error::from_raw_os_error(code),
        })
    }
}

struct Endpoint {
    delegate: Arc<dyn LocalIpc>,
    answers: Answers,
}

struct Listener {
    delegate: Box<dyn IpcListener>,
    answers: Answers,
}

impl LocalIpc for Endpoint {
    fn address(&self) -> Result<EndpointAddress, PlatformError> {
        self.delegate.address()
    }

    fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError> {
        Ok(Box::new(Listener {
            delegate: self.delegate.bind(guard)?,
            answers: self.answers.clone(),
        }))
    }

    fn connect(&self, timeout: Duration) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        self.delegate.connect(timeout)
    }
}

impl IpcListener for Listener {
    fn accept(&mut self) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
        match self.answers.next() {
            Some(error) => Box::pin(async move { Err(error) }),
            None => self.delegate.accept(),
        }
    }
}

#[derive(Default)]
struct Markers(Mutex<Vec<&'static str>>);

impl TraceSink for Markers {
    fn event(&self, event: &TraceEvent) {
        if let Stage::Core(marker) = event.stage {
            self.0.lock().unwrap().push(marker);
        }
    }
}

impl Markers {
    fn count(&self, wanted: &str) -> usize {
        let markers = self.0.lock().unwrap();
        markers.iter().filter(|marker| **marker == wanted).count()
    }
}

/// A fake platform whose endpoint answers `answers` first, its other side, and the core's markers.
fn platform_with(root: &TempDir, answers: &Answers) -> (Platform, Platform, Arc<Markers>) {
    let markers = Arc::new(Markers::default());
    let mut config = FakeConfig::new(root.path());
    config.trace_sinks.push(markers.clone());
    let (mut platform, machine) = platform(config).unwrap();
    platform.ipc = Arc::new(Endpoint {
        delegate: platform.ipc.clone(),
        answers: answers.clone(),
    });
    (platform, machine.another_instance(), markers)
}

/// Runs a core on its own thread and gives its end.
fn serve(platform: Platform, pause: Option<Duration>) -> mpsc::Receiver<Result<(), StartError>> {
    let (ended, end) = mpsc::channel();
    thread::spawn(move || {
        let result = run_service(
            platform,
            Options::default(),
            ipc::default_limits(),
            Some(vec![Ipv4Addr::LOCALHOST]),
            |service| {
                if let Some(pause) = pause {
                    service.accept_pause.set(pause).expect("new service");
                }
            },
        );
        let _ = ended.send(result);
    });
    end
}

#[test]
fn the_core_accepts_the_next_connection_after_an_error_that_passes() {
    let root = tempfile::tempdir().unwrap();
    let codes = codes();
    let answers = Answers::new(&[codes.limit, codes.aborted], false);
    let (platform, client, markers) = platform_with(&root, &answers);
    let mut core = Core::start(platform, client);
    let mut connection = core.connect();
    core.greet(&mut *connection);
    assert!(
        answers.codes.lock().unwrap().is_empty(),
        "both errors came before the connection"
    );
    assert_eq!(core.stop(&mut *connection)["code"], "shutting_down");
    assert_eq!(
        markers.count("endpoint.accept_waits"),
        1,
        "one marker for a row of errors"
    );
}

#[test]
fn a_broken_listener_still_ends_the_core_with_its_reason() {
    let root = tempfile::tempdir().unwrap();
    let answers = Answers::new(&[codes().broken], false);
    let (platform, _client, markers) = platform_with(&root, &answers);
    let refusal = serve(platform, None)
        .recv_timeout(SHUTDOWN_BUDGET)
        .expect("the core ends by itself")
        .expect_err("with a reason");
    assert_eq!(refusal.exit_status(), 4);
    let report: Value = serde_json::from_str(&refusal.to_string()).unwrap();
    assert_eq!(report["error"], "endpoint_unavailable", "{report}");
    assert_eq!(markers.count("endpoint.accept_waits"), 0);
}

/// The pause is an hour here: a core that waited anywhere but in the accept it can drop would not
/// take the stop before the bound, and the platform would have to force it.
#[test]
fn a_stop_is_taken_during_the_pause_after_a_failed_accept() {
    let root = tempfile::tempdir().unwrap();
    let answers = Answers::new(&[codes().limit], true);
    let (platform, client, markers) = platform_with(&root, &answers);
    let end = serve(platform, Some(Duration::from_secs(3600)));
    let deadline = Instant::now() + BOUND;
    while markers.count("endpoint.accept_waits") == 0 {
        assert!(Instant::now() < deadline, "the core met the limit");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(client.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
    end.recv_timeout(BOUND)
        .expect("the core ended")
        .expect("in order");
    assert_eq!(markers.count("store.closed"), 1);
}
