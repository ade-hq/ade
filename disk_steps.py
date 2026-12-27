# The probe's own change: every step of a core's stop with its time, and stalls of the whole process.
def change(path, pairs):
    text = open(path, encoding="utf-8", newline="").read()
    for old, new in pairs:
        assert text.count(old) == 1, (path, text.count(old), old)
        text = text.replace(old, new)
    open(path, "w", encoding="utf-8", newline="").write(text)
M = "crates/ade-core/src/supervisor/mod.rs"
L = "crates/ade-core/src/pty/lifecycle.rs"
T = "crates/ade-core/src/ipc/control/tests.rs"
W = "crates/ade-core/src/accounts/whole_run.rs"
def after(line, step, name="service", at="asked_to_stop"):
    pad = line[: len(line) - len(line.lstrip())]
    return (line, f'{line}{pad}probe_step(&{name}, {at}, "{step}");\n')
change(M, [
    ("pub(crate) fn now() -> i64 {\n", '''pub(crate) fn probe_step(service: &Service, asked: Instant, step: &str) {
    println!("stop: {:p} {} ms {step} at {}", service, asked.elapsed().as_millis(), now());
}

pub(crate) fn now() -> i64 {
'''),
    after("    service.accounts.folders.begin_stop();\n", "folders told"),
    after("    service.lan.shutdown();\n", "lan down"),
    after("    let remote = service.remote.shutdown();\n", "remote told"),
    after("    service.pty.begin_stop();\n", "terminals told"),
    after("    service.accounts.installs.begin_stop();\n", "installs told"),
    after('            service.trace("requests.drain_timeout");\n        }\n', "requests drained"),
    ("            stopping.pty.stop_all(&stopping);\n", '            probe_step(&stopping, asked_to_stop, "terminals begin");\n            stopping.pty.stop_all(&stopping);\n            probe_step(&stopping, asked_to_stop, "terminals ended");\n'),
    after("        let idle = idle.map_err(|_| StartError::internal())?;\n", "installs and meetings idle"),
    ("        clients.shutdown().await;\n", '        clients.shutdown().await;\n        probe_step(&service, asked_to_stop, "connections closed");\n'),
    after("        while daily_backup.join_next().await.is_some() {}\n", "backup ended"),
    ('            closing.trace("store.closed");\n', '            closing.trace("store.closed");\n            probe_step(&closing, asked_to_stop, "store closed");\n'),
    after("    let ended = tokio::task::spawn_blocking(move || folders.wait_idle(left)).await;\n", "account clients ended"),
])
change(L, [
    ("            for session in self.all() {\n                let store = &store;\n", "            let probe_from = std::time::Instant::now();\n            for session in self.all() {\n                let store = &store;\n"),
    ('                    let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");\n                    // recovery.md: the orderly', '                    let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");\n                    crate::supervisor::probe_step(service, probe_from, "one terminal: lock won");\n                    // recovery.md: the orderly'),
    ("                    let final_seq = session.ring.head();\n                    session.lock_streams().end(\n                        &service.hub,\n                        StreamEndReason::CoreStopping,", '                    crate::supervisor::probe_step(service, probe_from, "one terminal: ended");\n                    let final_seq = session.ring.head();\n                    session.lock_streams().end(\n                        &service.hub,\n                        StreamEndReason::CoreStopping,'),
    ("        // A move's thread ends at its next step, with nothing written: the\n", '        let probe_from = std::time::Instant::now();\n        crate::supervisor::probe_step(service, probe_from, "moves: waits");\n        // A move\'s thread ends at its next step, with nothing written: the\n'),
    ("        self.join_moves();\n    }\n}\n", '        self.join_moves();\n        crate::supervisor::probe_step(service, probe_from, "moves: ended");\n    }\n}\n'),
])
change(W, [
    ("    fn stops(&self) -> bool {\n", '''    pub(crate) fn probe_state(&self) -> String {
        self.state.try_lock().map_or_else(
            |_| "folders locked".into(),
            |state| format!("taken {}, beside {}, introduced {}, stopping {}", state.taken.len(),
                state.beside.len(), state.introduced.len(), state.stopping),
        )
    }

    fn stops(&self) -> bool {
'''),
])
change(T, [
    ("impl Drop for Core {\n    fn drop(&mut self) {\n", '''/// Says when no thread of this process ran for more than a second.
fn probe_beat() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // How long the disk of the tests needs to take a small file, said when it is over 300 ms.
        thread::spawn(|| {
            let path = std::env::temp_dir().join(format!("probe-disk-{}", std::process::id()));
            let mut longest = 0;
            loop {
                let from = std::time::Instant::now();
                let mut file = std::fs::File::create(&path).unwrap();
                std::io::Write::write_all(&mut file, &[7; 4096]).unwrap();
                file.sync_all().unwrap();
                drop(file);
                let took = from.elapsed().as_millis();
                longest = longest.max(took);
                if took > 300 {
                    println!("stop: DISK took {took} ms up to {}, longest {longest}", now());
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
        thread::spawn(|| {
            loop {
                let from = std::time::Instant::now();
                thread::sleep(Duration::from_millis(100));
                if from.elapsed() > Duration::from_secs(1) {
                    println!("stop: STALL of {} ms up to {}", from.elapsed().as_millis(), now());
                }
            }
        });
    });
}

impl Drop for Core {
    fn drop(&mut self) {
        println!("stop: {:p} ASKED at {} by {:?}", self.service.as_ptr(), now(), thread::current().name());
'''),
    ("            if self.lifetime.stop(BOUND).unwrap() == Stopped::Forced {\n", '''            let probe_stopped = self.lifetime.stop(BOUND).unwrap();
            if probe_stopped == Stopped::Forced {
                let folders = self.service.upgrade().map(|service| service.accounts.folders.probe_state());
                println!("stop: {:p} FORCED at {}, {folders:?}; {}", self.service.as_ptr(), now(), self.start_steps());
'''),
    ("        let trace = Arc::new(Trace::default());\n        let mut config = FakeConfig::new(&path);\n", "        probe_beat();\n        let trace = Arc::new(Trace::default());\n        let mut config = FakeConfig::new(&path);\n"),
])
