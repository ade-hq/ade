//! Native PTY and process rows of platform.md 9.3, in session mode and in a delegated scope.
#![cfg(target_os = "linux")]

#[path = "../contract/mod.rs"]
mod suite;

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use ade_platform::{
    Containment, Delivery, LaunchSpec, PipedStdio, PlatformError, PtyChild, PtyControl, PtyInput,
    PtyOutput, PtySize, PtySystem, Signal, StopReport, TerminalState, UnitState,
};
use suite::harness::{
    Collect, Env, WAIT, bounded, marker_pid, native, size, wait_marker, wait_until,
};

const SCOPE_RUN: &str = "ADE_LINUX_TEST_CGROUP";
const NO_PIPES: PipedStdio = PipedStdio {
    stdin: false,
    stdout: false,
    stderr: false,
};

crate::pty_tests!(crate::with_write_observation);
crate::process_tests!(crate::suite::harness::native);

#[test]
fn cooked_erase_removes_one_utf8_character() {
    bounded("cooked_erase_removes_one_utf8_character", || {
        let env = native("cooked_erase_removes_one_utf8_character");
        let mut spec = env.spec(&[]);
        spec.program = Path::new("/bin/sh").to_owned();
        spec.args = [
            "-ec",
            "stty icanon -echo erase '^?'; printf 'ready\\n'; \
             IFS= read -r value; printf '%s' \"$value\" | od -An -tx1",
        ]
        .map(Into::into)
        .into();
        let sink = Arc::new(Collect::default());
        let mut child = env
            .platform
            .pty
            .spawn(&spec, size(80, 24), sink.clone())
            .expect("PTY spawn");
        assert!(
            sink.wait_bytes(b"ready", WAIT),
            "the cooked reader is ready"
        );
        let input = "AЖ\u{7f}B\n".as_bytes();
        assert_eq!(child.input.write(input, WAIT).unwrap(), input.len());
        assert_eq!(sink.wait_closed(WAIT).as_deref(), Some("eof"));
        let bytes = sink.snapshot(|state| state.bytes.clone());
        let output = String::from_utf8(bytes).expect("the hex output is UTF-8");
        assert_eq!(
            output.split_whitespace().collect::<Vec<_>>(),
            ["ready", "41", "42"],
            "Backspace must erase both bytes of Ж"
        );
    });
}

#[test]
fn cgroup_contract() {
    bounded("cgroup_contract", || {
        // The job is a system service of the runner user. Its lingering user manager owns
        // the transient test scope and reclaims its processes even if the child test panics.
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let runtime = format!("/run/user/{uid}");
        let status = Command::new("systemd-run")
            .args([
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "-p",
                "Delegate=yes",
                "--",
            ])
            .arg(std::env::current_exe().expect("native test binary"))
            .args(["--skip", "cgroup_contract", "--nocapture"])
            .env("XDG_RUNTIME_DIR", &runtime)
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={runtime}/bus"),
            )
            .env(SCOPE_RUN, "1")
            .env(ade_platform::fixture_fs::NESTED_TEST_HARNESS, "1")
            .status()
            .expect("launch the native contract suite in a delegated scope");
        assert!(status.success(), "the delegated native suite: {status}");
    });
}

#[test]
fn containment_mode() {
    bounded("containment_mode", || {
        let env = native("containment_mode");
        if std::env::var_os(SCOPE_RUN).is_none() {
            let child = env.spawn_piped(&["--no-read"], NO_PIPES);
            assert!(matches!(
                child.tree.containment(),
                Containment::Session { .. }
            ));
            writeln!(std::io::stderr().lock(), "ADE Linux native mode: session").unwrap();
            return;
        }

        // Run the nesting operation from the member, using its own cgroup path.
        let marker = env.marker("nested");
        let mut spec = env.spec(&[]);
        spec.program = Path::new("/bin/sh").to_owned();
        spec.args = vec![
            "-eu".into(),
            "-c".into(),
            r#"
            (
                IFS= read -r entry < /proc/self/cgroup
                nested=/sys/fs/cgroup${entry#0::}/nested
                mkdir "$nested"
                printf 0 > "$nested/cgroup.procs"
                exec "$1" --marker "$2" --no-read --ignore-hup --ignore-term
            ) &
            wait
            "#
            .into(),
            "ade-nested-cgroup".into(),
            env.fixture.clone().into(),
            marker.clone().into(),
        ];
        let child = env
            .platform
            .processes
            .spawn_piped(&spec, NO_PIPES)
            .expect("nested fixture");
        let Containment::Cgroup { path } = child.tree.containment() else {
            panic!(
                "the delegated scope produced {:?}",
                child.tree.containment()
            );
        };
        let entry =
            wait_marker(&marker, WAIT, |line| line.starts_with("entry ")).expect("nested member");
        let pid = marker_pid(&entry);
        wait_marker(&marker, WAIT, |line| line == "ready").expect("nested member ready");
        assert_eq!(
            std::fs::read_to_string(format!("/proc/{pid}/cgroup")).expect("nested membership"),
            format!("0::{path}/nested\n"),
        );
        let members = child.tree.members().expect("walk the unit");
        assert!(members.complete);
        assert!(members.processes.iter().any(|member| member.pid == pid));
        assert!(matches!(child.tree.unit().unwrap(), UnitState::Live { members } if members >= 2));
        let report = child
            .tree
            .stop(Signal::Hangup, Duration::ZERO)
            .expect("stop the nested unit");
        assert!(report.forced);
        assert_eq!(report.unit, UnitState::Empty);
        assert_eq!(child.tree.unit().unwrap(), UnitState::Empty);
        assert!(child.tree.members().unwrap().processes.is_empty());
        eprintln!("ADE Linux native mode: cgroup (tree_nested_cgroup passed)");
    });
}

fn with_write_observation(name: &'static str) -> Env {
    let mut env = native(name);
    if name == "pty_input_closed" {
        env.platform.pty = Arc::new(ObservedPty(env.platform.pty.clone()));
    }
    env
}

struct ObservedPty(Arc<dyn PtySystem>);

impl PtySystem for ObservedPty {
    fn spawn(
        &self,
        spec: &LaunchSpec,
        size: PtySize,
        sink: Arc<dyn PtyOutput>,
    ) -> Result<PtyChild, PlatformError> {
        let child = self.0.spawn(spec, size, sink)?;
        let writer = Arc::new(AtomicI32::new(0));
        Ok(PtyChild {
            tree: child.tree,
            input: Box::new(ObservedInput {
                inner: child.input,
                writer: writer.clone(),
            }),
            control: Box::new(ObservedControl {
                inner: child.control,
                writer,
            }),
        })
    }
}

struct ObservedInput {
    inner: Box<dyn PtyInput>,
    writer: Arc<AtomicI32>,
}

impl PtyInput for ObservedInput {
    fn write(&mut self, bytes: &[u8], wait: Duration) -> Result<usize, PlatformError> {
        // The shared row uses a 30 s wait only for the call it expects close to cancel.
        if wait == Duration::from_secs(30) {
            // SAFETY: gettid has no preconditions.
            self.writer
                .store(unsafe { libc::gettid() }, Ordering::Release);
        }
        self.inner.write(bytes, wait)
    }
}

struct ObservedControl {
    inner: Box<dyn PtyControl>,
    writer: Arc<AtomicI32>,
}

impl PtyControl for ObservedControl {
    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        let observed = wait_until(Duration::from_millis(200), || {
            let tid = self.writer.load(Ordering::Acquire);
            if tid == 0 {
                return false;
            }
            // ppoll with two descriptors is the real wait on the PTY and close pipe. The
            // preceding zero-duration cancellation check polls only one descriptor.
            std::fs::read_to_string(format!("/proc/self/task/{tid}/syscall"))
                .ok()
                .is_some_and(|line| {
                    let fields: Vec<_> = line.split_ascii_whitespace().take(3).collect();
                    fields
                        .first()
                        .and_then(|nr| nr.parse::<libc::c_long>().ok())
                        == Some(libc::SYS_ppoll)
                        && fields.get(2) == Some(&"0x2")
                })
        });
        assert!(
            observed,
            "the native writer was waiting for room before close"
        );
        self.inner.close(grace)
    }

    fn resize(&self, size: PtySize) -> Result<(), PlatformError> {
        self.inner.resize(size)
    }
    fn size(&self) -> PtySize {
        self.inner.size()
    }
    fn interrupt_foreground(&self) -> Result<Delivery, PlatformError> {
        self.inner.interrupt_foreground()
    }
    fn detach_output(&self) {
        self.inner.detach_output();
    }
    fn state(&self) -> TerminalState {
        self.inner.state()
    }
}
