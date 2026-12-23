//! Native macOS IPC and detached core lifetime (contract 9.3).
#![cfg(target_os = "macos")]

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;
use std::time::Duration;

use ade_platform::{
    Autostart, EndpointAddress, IfCoreRunning, PlatformError, Started, Stopped, Supervisor,
};
use suite::harness::{
    CoreStart, WAIT, bounded, marker_pid, native, native_own_paths, runtime, wait_marker,
};

#[path = "../contract/mod.rs"]
mod suite;

crate::ipc_tests!(crate::suite::harness::native);
crate::lifetime_tests!(crate::suite::harness::native);

/// Control 3.3: a process whose parent runs in the role tab is inside even after it leaves the
/// tab's session, and the test process outside the tab is not.
#[test]
fn a_role_tab_contains_a_child_that_left_its_session() {
    bounded("a_role_tab_contains_a_child_that_left_its_session", || {
        let env = native("a_role_tab_contains_a_child_that_left_its_session");
        assert!(
            env.platform.pty.has_cgroup_containment(),
            "the start-up test of the audit token passes"
        );
        let marker = env.marker("left");
        let (child, _) = env.spawn_pty(&[
            "--grandchild",
            "--setsid",
            "--marker",
            marker.to_str().unwrap(),
        ]);
        let left = marker_pid(
            &wait_marker(&marker, WAIT, |line| line.starts_with("grandchild "))
                .expect("grandchild"),
        );
        let root = child.tree.identity().pid;
        assert_eq!(child.tree.contains(root), Some(true));
        assert_eq!(child.tree.contains(left), Some(true));
        assert_eq!(child.tree.contains(std::process::id()), Some(false));
    });
}

/// Control 3.3: once the process that opened a connection has exited, its pid no longer names
/// it, while the connection stays open in the core.
#[test]
fn a_connection_from_an_exited_process_is_not_the_same_process() {
    bounded(
        "a_connection_from_an_exited_process_is_not_the_same_process",
        || {
            let env = native("a_connection_from_an_exited_process_is_not_the_same_process");
            let guard = env.platform.lifetime.acquire_instance().expect("lock");
            let mut listener = env.platform.ipc.bind(&guard).expect("bind");
            let EndpointAddress::UnixSocket(path) = env.platform.ipc.address().expect("address")
            else {
                panic!("macOS listens on a Unix socket");
            };
            // SAFETY: zero initialization provides the terminator of the path.
            let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            address.sun_len = size_of::<libc::sockaddr_un>() as u8;
            address.sun_family = libc::AF_UNIX as libc::sa_family_t;
            let bytes = path.as_os_str().as_encoded_bytes();
            assert!(bytes.len() < address.sun_path.len(), "a short socket path");
            for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
                *slot = *byte as libc::c_char;
            }
            let mut release = [0; 2];
            // SAFETY: release has room for the two descriptors.
            assert_eq!(unsafe { libc::pipe(release.as_mut_ptr()) }, 0);
            // SAFETY: the child calls only socket, connect, read and _exit, which are
            // async-signal-safe, so forking a threaded test process is sound.
            let peer = unsafe { libc::fork() };
            if peer == 0 {
                // SAFETY: as above; address and byte outlive the calls.
                unsafe {
                    let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                    libc::connect(
                        socket,
                        (&raw const address).cast(),
                        size_of::<libc::sockaddr_un>() as libc::socklen_t,
                    );
                    let mut byte = 0u8;
                    libc::read(release[0], (&raw mut byte).cast(), 1);
                    libc::_exit(0);
                }
            }
            assert!(peer > 0, "fork");
            let accepted = runtime().block_on(listener.accept()).expect("accept");
            assert_eq!(accepted.peer.pid, Some(peer as u32));
            assert!(env.platform.ipc.same_peer_process(peer as u32));

            let byte = 1u8;
            // SAFETY: release[1] is the open write end and byte is one readable byte.
            assert_eq!(
                unsafe { libc::write(release[1], (&raw const byte).cast(), 1) },
                1
            );
            let mut status = 0;
            // SAFETY: peer is this process's child and status is writable.
            assert_eq!(unsafe { libc::waitpid(peer, &mut status, 0) }, peer);
            assert!(
                !env.platform.ipc.same_peer_process(peer as u32),
                "the connection is still open, and its process is gone"
            );
            drop(accepted);
        },
    );
}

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
            let env =
                native_own_paths("a_test_root_too_long_for_the_socket_is_refused_and_never_moved");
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
