//! Native Linux IPC, lifetime, paths, shell and Secret Service rows (contract 9.3).
#![cfg(target_os = "linux")]

#[path = "../contract/mod.rs"]
mod suite;

#[test]
fn native_startup_reaps_fixture_that_never_serves() {
    use std::time::Instant;

    use suite::harness::{WAIT, native};

    let mut env = native("native_startup_reaps_fixture_that_never_serves");
    env.fixture = env.dir.join("never-serves");
    // The helper passes --marker first. exec retains the PID and gives the red run a
    // separate fail-safe deadline if the cleanup assertion fails.
    ade_platform::fixture_fs::write_script(
        &env.fixture,
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > fixture.pid\nprintf 'locked\\n' > \"$3\"\nexec /usr/bin/sleep 35\n",
        0o700,
    )
    .expect("write the startup fixture");

    let started = Instant::now();
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| env.start_core(false, None)));
    let elapsed = started.elapsed();
    let pid: libc::pid_t = std::fs::read_to_string(env.dir.join("fixture.pid"))
        .expect("fixture reports its PID before taking the lock")
        .trim()
        .parse()
        .expect("fixture PID");
    // SAFETY: this PID is our unreaped direct child, or has already been reaped by the guard.
    let reap = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
    if reap == 0 {
        // SAFETY: the fixture's 35 s failsafe has not elapsed during the 20 s startup wait.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
        }
    }
    assert!(result.is_err(), "the core never serves");
    assert!(
        elapsed <= WAIT + std::time::Duration::from_secs(3),
        "{elapsed:?}"
    );
    assert!(reap < 0, "startup timed out and left its child unreaped");
}

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use ade_platform::{InstancePhase, PlatformConfig, StartWait, Started, Stopped, Supervisor};
use suite::harness::{Env, SLACK, WAIT, bounded, native, wait_marker, wait_until};

crate::ipc_tests!(crate::suite::harness::native);
crate::paths_tests!(crate::suite::harness::native_own_paths);
crate::shell_tests!(crate::suite::harness::native_own_paths);
crate::contract_group!(lifetime, crate::suite::harness::native, lifetime:
    instance_second_refused, instance_released_on_kill, instance_record,
    lifetime_stop_request, lifetime_stop_graceful_then_forced, lifetime_stop_budget,
    lifetime_stop_wrong_identity, lifetime_stop_and_hold);

const CONTEXT: &str = "ADE_L2_CI_CONTEXT";

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = wait_until(Duration::from_secs(2), || {
                matches!(self.0.try_wait(), Ok(Some(_)))
            });
        }
    }
}

/// Set the context before exec instead of mutating this test process's environment.
fn in_context(name: &'static str, context: &'static str, body: impl FnOnce() + Send + 'static) {
    bounded(name, move || {
        if std::env::var_os(CONTEXT).is_some_and(|v| v == context) {
            body();
            return;
        }
        let scratch = native(name);
        let exe = std::env::current_exe().expect("the native test binary");
        let mut command = match context {
            "systemd" => {
                // SAFETY: getuid has no preconditions.
                let uid = unsafe { libc::getuid() };
                let runtime = format!("/run/user/{uid}");
                assert!(
                    PathBuf::from(&runtime).join("bus").exists(),
                    "CI runner user bus"
                );
                let mut command = Command::new(&exe);
                command.env("XDG_RUNTIME_DIR", &runtime).env(
                    "DBUS_SESSION_BUS_ADDRESS",
                    format!("unix:path={runtime}/bus"),
                );
                command
            }
            "keyring" => {
                let home = scratch.dir.join("keyring-home");
                let runtime = home.join("runtime");
                std::fs::create_dir_all(&runtime).expect("scratch keyring runtime");
                std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700))
                    .expect("private keyring runtime");
                assert!(
                    home.starts_with(&scratch.dir),
                    "keyring home is private to the test"
                );
                let mut command = Command::new("dbus-run-session");
                command
                    .args([
                        "--",
                        "/bin/sh",
                        "-eu",
                        "-c",
                        KEYRING_SCRIPT,
                        "ade-keyring-fixture",
                    ])
                    .arg(&exe)
                    .env("HOME", &home)
                    .env("XDG_DATA_HOME", home.join("data"))
                    .env("XDG_CONFIG_HOME", home.join("config"))
                    .env("XDG_CACHE_HOME", home.join("cache"))
                    .env("XDG_RUNTIME_DIR", runtime)
                    .env("GNOME_KEYRING_TEST_PROMPTER", KEYRING_PROMPTER)
                    .env_remove("GNOME_KEYRING_CONTROL")
                    .env_remove("DISPLAY")
                    .env_remove("WAYLAND_DISPLAY");
                command
            }
            "detached" => {
                let mut command = Command::new(&exe);
                command
                    .env("HOME", scratch.dir.join("detached-home"))
                    .env(
                        "DBUS_SESSION_BUS_ADDRESS",
                        format!("unix:path={}/missing-bus", scratch.dir.display()),
                    )
                    .env_remove("XDG_RUNTIME_DIR");
                command
            }
            _ => unreachable!("unknown Linux test context"),
        };
        let mut child = ChildGuard(
            command
                .env(CONTEXT, context)
                .args(["--exact", name, "--nocapture"])
                .spawn()
                .expect("start isolated Linux contract row"),
        );
        let mut status = None;
        assert!(
            wait_until(Duration::from_secs(85), || {
                status = child.0.try_wait().expect("wait for isolated row");
                status.is_some()
            }),
            "isolated row {name} timed out"
        );
        assert!(
            status.expect("isolated row exited").success(),
            "isolated row {name} failed"
        );
    });
}

const KEYRING_PROMPTER: &str = "org.ade.TestSecretPrompter";
const KEYRING_SCRIPT: &str = r#"
control="$XDG_RUNTIME_DIR/keyring"
mkdir -m 700 "$control"
printf %s ade-throwaway-fixture | gnome-keyring-daemon \
  --daemonize --unlock --components=secrets --control-directory="$control" >/dev/null
gdbus wait --session --timeout=5 org.freedesktop.secrets
gdbus call --session --dest org.freedesktop.secrets \
  --object-path /org/freedesktop/secrets --method org.freedesktop.Secret.Service.SetAlias \
  default /org/freedesktop/secrets/collection/login >/dev/null
exec "$@"
"#;

struct Unit {
    env: Env,
    label: String,
}

impl Unit {
    fn new(name: &'static str) -> Self {
        let env = native(name);
        let suite::harness::Side::Native(config) = &env.side else {
            unreachable!()
        };
        let suffix = config
            .instance_suffix
            .as_deref()
            .expect("unique unit suffix");
        Self {
            label: format!("ade-core-test-{suffix}.service"),
            env,
        }
    }

    fn ctl(&self, args: &[&str]) -> std::process::Output {
        assert!(self.label.starts_with("ade-core-test-"));
        Command::new("systemctl")
            .args(["--user", "--no-pager"])
            .args(args)
            .arg(&self.label)
            .output()
            .expect("test systemctl")
    }

    fn install(&self, path: &std::path::Path) {
        assert_eq!(
            self.env
                .platform
                .lifetime
                .install(path)
                .expect("install the test unit"),
            ade_platform::Installed::Yes,
        );
    }

    fn start(&self) -> u32 {
        assert_eq!(
            self.env
                .platform
                .lifetime
                .start(StartWait::ServiceReady(WAIT))
                .expect("start test unit"),
            Started::ServiceManager,
        );
        let status = self
            .env
            .platform
            .lifetime
            .status()
            .expect("test unit status");
        assert_eq!(status.supervisor, Supervisor::SystemdUser);
        status.pid.expect("managed core process")
    }

    fn wrapper(&self, script: &str) -> PathBuf {
        std::os::unix::fs::symlink(&self.env.fixture, self.env.dir.join("fixture"))
            .expect("link to the fixture binary");
        let path = self.env.dir.join("service-fixture");
        ade_platform::fixture_fs::write_script(&path, script, 0o700)
            .expect("write the executable fixture wrapper");
        path
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        let _ = self.env.platform.lifetime.stop(Duration::ZERO);
        let _ = self.ctl(&["stop", "--no-block"]);
        let _ = self.ctl(&["kill", "--kill-whom=all", "--signal=SIGKILL"]);
        let _ = self.env.platform.lifetime.uninstall();
        let _ = self.ctl(&["reset-failed"]);
    }
}

macro_rules! managed_rows {
    ($($name:ident),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                in_context(stringify!($name), "systemd", || {
                    let unit = Unit::new(stringify!($name));
                    suite::lifetime::$name(&unit.env);
                });
            }
        )+
    };
}

managed_rows!(
    lifetime_install_uninstall,
    lifetime_start_idempotent,
    autostart_toggle,
    autostart_off_keeps_core
);

#[test]
fn rendezvous_no_xdg() {
    in_context("rendezvous_no_xdg", "detached", || {
        let platform = ade_platform::native(PlatformConfig::default()).expect("construct platform");
        assert_eq!(
            platform
                .paths
                .rendezvous()
                .expect_err("runtime error")
                .code(),
            "runtime_dir_unavailable"
        );
        assert_eq!(
            platform
                .lifetime
                .acquire_instance()
                .expect_err("start refused")
                .code(),
            "runtime_dir_unavailable"
        );
        assert!(platform.paths.dirs().runtime.as_os_str().is_empty());
    });
}

#[test]
fn lifetime_detached_without_manager() {
    in_context("lifetime_detached_without_manager", "detached", || {
        suite::lifetime::lifetime_start_idempotent(&native("lifetime_detached_without_manager"));
    });
}

/// systemd's core writes to the journal, so only a detached one has the log.
#[test]
fn lifetime_core_log_bounded() {
    in_context("lifetime_core_log_bounded", "detached", || {
        suite::lifetime::lifetime_core_log_bounded(&native("lifetime_core_log_bounded"));
    });
}

#[test]
fn lifetime_notify() {
    in_context("lifetime_notify", "systemd", || {
        let unit = Unit::new("lifetime_notify");
        let wrapper = unit.wrapper(
            r#"#!/bin/sh
scratch=${0%/*}
exec "$scratch/fixture" --marker "$scratch/lifecycle" "$@"
"#,
        );
        unit.install(&wrapper);
        let version = Command::new("systemctl")
            .args(["--version"])
            .output()
            .expect("systemd version");
        let version = String::from_utf8(version.stdout).expect("version text");
        writeln!(
            std::io::stderr().lock(),
            "ADE L2 LX {}",
            version.lines().next().expect("version line")
        )
        .unwrap();
        unit.start();
        let record = unit.env.platform.lifetime.running().unwrap().unwrap();
        assert_eq!(record.phase, InstancePhase::Serving);
        assert_eq!(
            unit.env
                .platform
                .lifetime
                .stop(WAIT)
                .expect("stop managed core"),
            Stopped::Graceful
        );
        let marks = ade_platform::fake::fixture::read_markers(&unit.env.dir.join("lifecycle"));
        assert!(
            marks
                .iter()
                .any(|line| line == "stop-requested ServiceManager"),
            "{marks:?}"
        );
        assert!(marks.iter().any(|line| line == "stopping"), "{marks:?}");
    });
}

#[test]
fn lifetime_stop_budget_managed() {
    in_context("lifetime_stop_budget_managed", "systemd", || {
        let unit = Unit::new("lifetime_stop_budget_managed");
        let wrapper = unit.wrapper(
            r#"#!/bin/sh
exec "${0%/*}/fixture" --ignore-term "$@"
"#,
        );
        unit.install(&wrapper);
        unit.start();
        let budget = Duration::from_secs(5);
        let began = Instant::now();
        assert_eq!(
            unit.env
                .platform
                .lifetime
                .stop(budget)
                .expect("stop managed core"),
            Stopped::Forced
        );
        let elapsed = began.elapsed();
        writeln!(
            std::io::stderr().lock(),
            "ADE L2 managed stop budget 5 s: {elapsed:?}"
        )
        .unwrap();
        assert!(
            elapsed >= budget && elapsed <= budget + ade_platform::STOP_EXTRA + SLACK,
            "{elapsed:?}"
        );
    });
}

#[test]
fn lifetime_crash_cleanup() {
    in_context("lifetime_crash_cleanup", "systemd", || {
        let unit = Unit::new("lifetime_crash_cleanup");
        let wrapper = unit.wrapper(
            r#"#!/bin/sh
set -eu
scratch=${0%/*}
if mkdir "$scratch/first" 2>/dev/null; then
  IFS= read -r entry < /proc/self/cgroup
  group=/sys/fs/cgroup${entry#0::}
  nested=${group%/*}/l2-crash-child
  mkdir "$nested"
  (
    printf 0 > "$nested/cgroup.procs"
    exec /usr/bin/sleep 60
  ) &
  printf '%s\n' "$!" > "$scratch/member"
else
  read -r old < "$scratch/member"
  if [ -r "/proc/$old/stat" ]; then
    read -r stat < "/proc/$old/stat" || stat=
    case "${stat##*) }" in
      ''|Z\ *|X\ *) ;;
      *) printf '%s\n' live > "$scratch/restart-found-member" ;;
    esac
  fi
fi
exec "$scratch/fixture" --marker "$scratch/lifecycle" "$@"
"#,
        );
        unit.install(&wrapper);
        let old = unit.start();
        let member: u32 = std::fs::read_to_string(unit.env.dir.join("member"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(wait_until(WAIT, || std::fs::read_to_string(format!(
            "/proc/{member}/cgroup"
        ))
        .is_ok_and(|entry| entry.trim_end().ends_with("/l2-crash-child"))));
        let began = Instant::now();
        let result = unit.ctl(&["kill", "--kill-whom=main", "--signal=SIGKILL"]);
        assert!(result.status.success(), "kill only the crashed core");
        assert!(
            wait_until(WAIT, || {
                match std::fs::read_to_string(format!("/proc/{member}/stat")) {
                    Ok(stat) => stat
                        .rsplit_once(") ")
                        .is_some_and(|(_, tail)| tail.starts_with(['Z', 'X'])),
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                }
            }),
            "systemd did not kill the member in the delegated subgroup"
        );
        let elapsed = began.elapsed();
        writeln!(
            std::io::stderr().lock(),
            "ADE L2 managed crash to member exit: {elapsed:?}"
        )
        .unwrap();
        assert!(
            wait_until(
                WAIT,
                || matches!(unit.env.platform.lifetime.running(), Ok(Some(record))
            if record.process.pid != old && record.phase == InstancePhase::Serving)
            ),
            "systemd restarts the core"
        );
        assert!(
            !unit.env.dir.join("restart-found-member").exists(),
            "the old member lived at restart"
        );
        assert!(
            wait_marker(&unit.env.dir.join("lifecycle"), WAIT, |line| line
                == "serving")
            .is_some()
        );
    });
}

crate::contract_group!(sandbox_trace, crate::suite::harness::native, secrets:
    sandbox_none_in_s1, trace_file_lines, trace_never_blocks);

fn with_keyring(name: &'static str, test: impl FnOnce(&Env) + Send + 'static) {
    in_context(name, "keyring", move || {
        let env = native(name);
        assert!(
            matches!(
                env.platform.secrets.status(),
                ade_platform::SecretStoreState::Available
            ),
            "the throwaway default collection must be available before running {name}"
        );
        test(&env);
    });
}

macro_rules! keyring_rows {
    ($($name:ident),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                with_keyring(stringify!($name), suite::secrets::$name);
            }
        )+
    };
}

keyring_rows!(
    secrets_round_trip,
    secrets_size_cap,
    secrets_canary_not_in_errors_or_traces
);

fn lock_collection() {
    suite::harness::runtime().block_on(async {
        let service = oo7::dbus::Service::new()
            .await
            .expect("throwaway GNOME Keyring");
        let collection = service
            .with_alias("default")
            .await
            .expect("collection alias")
            .expect("default collection");
        collection
            .lock(None)
            .await
            .expect("lock the throwaway collection");
        assert!(collection.is_locked().await.expect("collection state"));
    });
}

fn seed_entry(env: &Env) -> ade_platform::SecretKey {
    let key = ade_platform::SecretKey {
        account: "l2-throwaway-entry".into(),
    };
    let value = ade_platform::SecretValue::new(b"fixture".to_vec()).unwrap();
    env.platform
        .secrets
        .set(
            &key,
            "L2 throwaway entry",
            &value,
            ade_platform::Interaction::NotAllowed,
        )
        .expect("store the throwaway entry");
    key
}

/// GNOME Keyring's GCR backend calls this private-bus prompter. Replying "no" exercises
/// the daemon's real Secret Service Completed(dismissed=true) response without a desktop.
#[derive(Clone, Default)]
struct CancelPrompter(std::sync::Arc<std::sync::atomic::AtomicUsize>);

#[zbus::interface(name = "org.gnome.keyring.internal.Prompter")]
impl CancelPrompter {
    fn begin_prompting(
        &self,
        callback: zbus::wire::ObjectPath<'_>,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> zbus::fdo::Result<zbus::object_server::ResponseDispatchNotifier<()>> {
        Self::reply(callback, header, connection, "")
    }

    fn perform_prompt(
        &self,
        callback: zbus::wire::ObjectPath<'_>,
        _kind: &str,
        _properties: std::collections::HashMap<&str, zbus::wire::Variant<'_>>,
        _exchange: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> zbus::fdo::Result<zbus::object_server::ResponseDispatchNotifier<()>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self::reply(callback, header, connection, "no")
    }

    fn stop_prompting(&self, _callback: zbus::wire::ObjectPath<'_>) {}
}

impl CancelPrompter {
    fn reply(
        callback: zbus::wire::ObjectPath<'_>,
        header: zbus::message::Header<'_>,
        connection: &zbus::Connection,
        answer: &'static str,
    ) -> zbus::fdo::Result<zbus::object_server::ResponseDispatchNotifier<()>> {
        let sender = header
            .sender()
            .ok_or_else(|| zbus::fdo::Error::Failed("missing callback sender".into()))?
            .to_owned();
        let callback = callback.to_owned();
        let bus = connection.clone();
        // GCR installs its pending callback when it receives the BeginPrompting reply.
        Ok(zbus::object_server::ResponseDispatchNotifier::followed_by(
            (),
            connection,
            async move {
                let props = std::collections::HashMap::<&str, zbus::wire::Variant<'_>>::new();
                bus.call_method(
                    Some(sender.as_str()),
                    callback,
                    Some("org.gnome.keyring.internal.Prompter.Callback"),
                    "PromptReady",
                    &(answer, props, ""),
                )
                .await
                .expect("deliver the test prompter callback");
            },
        ))
    }

    fn start(&self, runtime: &tokio::runtime::Runtime) -> zbus::Connection {
        runtime.block_on(async {
            zbus::connection::Builder::session()
                .name(KEYRING_PROMPTER)
                .serve_at("/org/gnome/keyring/Prompter", self.clone())
                .build()
                .await
                .expect("own the test prompter name")
        })
    }

    fn calls(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[test]
fn secrets_status_silent() {
    with_keyring("secrets_status_silent", |env| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("run the test prompter");
        let prompter = CancelPrompter::default();
        let _prompt_service = prompter.start(&runtime);
        suite::secrets::secrets_status_silent(env);
        lock_collection();
        assert!(matches!(
            env.platform.secrets.status(),
            ade_platform::SecretStoreState::Locked
        ));
        assert_eq!(prompter.calls(), 0);
    });
}

#[test]
fn secrets_locked_not_allowed() {
    with_keyring("secrets_locked_not_allowed", |env| {
        let key = seed_entry(env);
        lock_collection();
        let result = env
            .platform
            .secrets
            .get(&key, ade_platform::Interaction::NotAllowed);
        assert!(
            matches!(
                result,
                Err(ade_platform::PlatformError::SecretStore {
                    state: ade_platform::SecretStoreState::Locked
                })
            ),
            "{result:?}"
        );
    });
}

#[test]
fn secrets_list_partial() {
    with_keyring("secrets_list_partial", |env| {
        suite::secrets::secrets_list_partial(env);
        let key = seed_entry(env);
        lock_collection();
        let list = env
            .platform
            .secrets
            .list(ade_platform::Interaction::NotAllowed)
            .expect("list a locked entry");
        assert!(list.partial && !list.keys.contains(&key));
    });
}

#[test]
fn secrets_prompt_dismissed() {
    with_keyring("secrets_prompt_dismissed", |env| {
        let key = seed_entry(env);
        lock_collection();
        // zbus serves callbacks concurrently with the blocking SecretStore API.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("run the test prompter");
        let prompter = CancelPrompter::default();
        let _prompt_service = prompter.start(&runtime);
        let result = env
            .platform
            .secrets
            .get(&key, ade_platform::Interaction::Allowed);
        assert_eq!(result.expect_err("dismissed prompt").code(), "user_denied");
        assert_eq!(prompter.calls(), 1);
    });
}

#[test]
fn lifetime_live_pid_with_wrong_start_time() {
    bounded("lifetime_live_pid_with_wrong_start_time", || {
        let env = native("lifetime_live_pid_with_wrong_start_time");
        let suite::harness::CoreStart::Serving(core) = env.start_core(false, None) else {
            panic!("fixture core did not start");
        };
        let mut record = env
            .platform
            .lifetime
            .running()
            .expect("running")
            .expect("live core");
        assert_eq!(record.process.pid, core.pid);
        let start = record.process.started.parse::<u64>().expect("start ticks");
        record.process.started = (start + 1).to_string();
        // Keep the fixture alive while substituting its record, so pidfd_open succeeds
        // and the start-time comparison has to reject the live PID.
        let rendezvous = env.platform.paths.rendezvous().expect("rendezvous");
        std::fs::write(
            rendezvous
                .runtime_dir
                .join(ade_platform::portable::names::INSTANCE_FILE),
            serde_json::to_vec(&record).expect("encode identity mismatch"),
        )
        .expect("replace the scratch record");
        assert_eq!(
            env.platform
                .lifetime
                .stop(Duration::from_millis(100))
                .expect("identity-checked stop"),
            Stopped::NotRunning
        );
        assert!(
            !env.core_exited(&core, Duration::from_millis(250)),
            "the different process stays live"
        );
    });
}

#[test]
fn sandbox_linux_qualifies_the_slave_and_rejects_failed_exec() {
    use ade_platform::{NetworkPolicy, SandboxCapability, SandboxProfile};
    use suite::harness::{Collect, native, size};
    let env = native("sandbox_linux_qualifies_the_slave_and_rejects_failed_exec");
    let platform = &env.platform;
    assert!(
        matches!(platform.sandbox.capability(), SandboxCapability::Bubblewrap {version, ..} if !version.is_empty())
    );
    platform
        .sandbox
        .preflight(platform.pty.as_ref())
        .expect("Bubblewrap on the controlling PTY");
    let mut spec = env.spec(&[]);
    spec.program = "/missing-sandbox-program".into();
    spec.cwd = "/".into();
    let profile = SandboxProfile {
        mounts: vec![],
        network: NetworkPolicy::Host,
        die_with_parent: false,
    };
    assert!(matches!(
        platform.sandbox.spawn(
            platform.pty.as_ref(),
            &spec,
            &profile,
            size(80, 24),
            std::sync::Arc::new(Collect::default())
        ),
        Err(ade_platform::PlatformError::InvalidInput {
            what: "worktree sandbox",
            ..
        })
    ));
}

#[test]
fn sandbox_confirms_piped_client_and_returns_its_host_pid() {
    use ade_platform::{NetworkPolicy, PipedStdio, SandboxProfile, Signal};
    let env = suite::harness::native("sandbox_confirms_piped_client_and_returns_its_host_pid");
    let platform = &env.platform;
    let sandbox = &platform.sandbox;
    assert_eq!(
        sandbox.worktree_unavailable(platform.pty.as_ref(), false),
        None
    );
    let mut spec = env.spec(&[]);
    spec.program = "/usr/bin/cat".into();
    spec.args.clear();
    spec.cwd = "/".into();
    let wrapped = sandbox
        .wrap(
            &spec,
            &SandboxProfile {
                mounts: vec![],
                network: NetworkPolicy::Host,
                die_with_parent: false,
            },
        )
        .unwrap();
    let child = platform
        .processes
        .spawn_piped(
            &wrapped,
            PipedStdio {
                stdin: true,
                stdout: true,
                stderr: false,
            },
        )
        .unwrap();
    let pid = sandbox
        .confirm(&wrapped, child.tree.as_ref())
        .unwrap()
        .unwrap();
    let executable = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap();
    let local = sandbox.namespace_pid(pid);
    let _ = child
        .tree
        .stop(Signal::Terminate, std::time::Duration::ZERO);
    assert_ne!(pid, child.tree.identity().pid);
    assert_eq!(executable, spec.program.canonicalize().unwrap());
    assert!(local.is_some_and(|pid| pid > 1));
}
