//! Native macOS IPC and detached core lifetime (contract 9.3).
#![cfg(target_os = "macos")]

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;
use std::time::Duration;

use ade_platform::{Autostart, IfCoreRunning, PlatformError, Started, Stopped, Supervisor};
use suite::harness::{CoreStart, bounded, native, native_own_paths, runtime};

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

/// The code of a refusal, or nothing when the call succeeded.
fn refusal<T>(result: Result<T, PlatformError>) -> Option<&'static str> {
    result.err().map(|error| error.code())
}

/// A test root is never moved to the user's cache directory (platform.md 2.1): with the macOS paths
/// themselves, a socket path of 103 bytes under it stays, and one of 104 is refused by every call
/// that names it, with nothing made in its place.
#[test]
fn a_test_root_too_long_for_the_socket_is_refused_and_never_moved() {
    bounded(
        "a_test_root_too_long_for_the_socket_is_refused_and_never_moved",
        || {
            let env = native_own_paths(
                "a_test_root_too_long_for_the_socket_is_refused_and_never_moved",
            );
            let root_for = |len: usize| {
                let used = env.dir.as_os_str().len() + "/run/core.sock".len() + 1;
                let room = len.checked_sub(used).expect("a short scratch directory");
                env.dir.join("r".repeat(room))
            };

            let fits = root_for(103);
            let platform = env.platform_at(&fits).expect("a platform under the root");
            let rendezvous = platform.paths.rendezvous().expect("a socket of 103 bytes");
            assert_eq!(rendezvous.runtime_dir, fits.join("run"));
            assert_eq!(rendezvous.endpoint.raw().len(), 103);

            let long = root_for(104);
            let platform = env.platform_at(&long).expect("a platform under the root");
            assert_eq!(platform.paths.dirs().runtime, long.join("run"));
            let too_long = Some("path_too_long");
            assert_eq!(refusal(platform.paths.rendezvous()), too_long);
            assert_eq!(refusal(platform.ipc.address()), too_long);
            let executor = runtime();
            let connect = executor.block_on(platform.ipc.connect(Duration::from_millis(100)));
            assert_eq!(refusal(connect), too_long);
            assert_eq!(refusal(platform.lifetime.acquire_instance()), too_long);
            assert!(!long.join("run").exists(), "nothing made under the root");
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
