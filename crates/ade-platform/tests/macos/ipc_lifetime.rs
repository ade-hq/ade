//! Native macOS IPC and detached core lifetime (contract 9.3).
#![cfg(target_os = "macos")]

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;
use std::time::Duration;

use ade_platform::{Autostart, IfCoreRunning, Started, Stopped, Supervisor};
use suite::harness::{CoreStart, bounded, native};

#[path = "../contract/mod.rs"]
mod suite;

crate::ipc_tests!(crate::suite::harness::native);
crate::lifetime_tests!(crate::suite::harness::native);

#[test]
fn lifetime_unsigned_detached_status() {
    bounded("lifetime_unsigned_detached_status", || {
        let env = native("lifetime_unsigned_detached_status");
        let lifetime = &env.platform.lifetime;
        lifetime.install(&env.fixture).expect("install");
        assert!(lifetime.set_autostart(true, IfCoreRunning::Keep).is_err());
        assert_eq!(lifetime.autostart().expect("autostart"), Autostart::Off);

        let started = lifetime.start(ade_platform::StartWait::No).expect("start");
        let Started::Detached { pid } = started else {
            panic!("expected a detached core, got {started:?}");
        };
        let disabled = lifetime.set_autostart(false, IfCoreRunning::Keep);
        let status = lifetime.status();
        assert_eq!(
            lifetime.stop(Duration::from_secs(5)).expect("stop"),
            Stopped::Graceful
        );
        assert_eq!(disabled.expect("disable autostart"), Autostart::Off);
        let status = status.expect("detached status");
        assert_eq!(status.supervisor, Supervisor::Detached);
        assert_eq!(status.pid, Some(pid));
    });
}

#[test]
fn lifetime_live_pid_with_wrong_start_time_is_untouched() {
    bounded(
        "lifetime_live_pid_with_wrong_start_time_is_untouched",
        || {
            let other = native("lifetime_live_pid_with_wrong_start_time_is_untouched");
            let CoreStart::Serving(child) = other.start_core(false, None) else {
                panic!("expected a live fixture");
            };
            let mut stale = other
                .platform
                .lifetime
                .running()
                .expect("running")
                .expect("record");
            let env = native("stale_record");
            let rendezvous = env.platform.paths.rendezvous().expect("rendezvous");
            env.platform
                .paths
                .ensure_private_dir(&rendezvous.runtime_dir)
                .expect("private runtime");
            stale.endpoint = rendezvous.endpoint;
            stale.process.started = "0".into();
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(
                    rendezvous
                        .runtime_dir
                        .join(ade_platform::portable::names::INSTANCE_FILE),
                )
                .expect("create a stale record");
            serde_json::to_writer(file, &stale).expect("write a stale record");

            assert_eq!(
                env.platform.lifetime.stop(Duration::ZERO).expect("stop"),
                Stopped::NotRunning
            );
            assert!(
                !other.core_exited(&child, Duration::ZERO),
                "the other process is still alive"
            );
        },
    );
}

#[test]
fn launch_agent_manuals_and_toolchain() {
    bounded("launch_agent_manuals_and_toolchain", || {
        fn read(program: &str, args: &[&str]) -> String {
            let output = Command::new(program)
                .args(args)
                .env("LC_ALL", "C")
                .env("MANPAGER", "/usr/bin/col -b")
                .output()
                .expect("run the macOS documentation command");
            assert!(output.status.success(), "{program}: {}", output.status);
            String::from_utf8_lossy(&output.stdout).into_owned()
        }

        let os = read("/usr/bin/sw_vers", &["-productVersion"]);
        let xcode = read("/usr/bin/xcodebuild", &["-version"]);
        let launchctl = read("/usr/bin/man", &["1", "launchctl"]);
        let plist = read("/usr/bin/man", &["5", "launchd.plist"]);
        assert!(launchctl.contains("kickstart"));
        assert!(plist.contains("RunAtLoad") && plist.contains("BundleProgram"));
        // Keep the manual provenance in the native job log even when the tests pass.
        writeln!(
            std::io::stderr().lock(),
            "M2 man pages on macOS {}, {}",
            os.trim(),
            xcode.trim().replace('\n', ", ")
        )
        .expect("report the macOS and Xcode versions");
    });
}
