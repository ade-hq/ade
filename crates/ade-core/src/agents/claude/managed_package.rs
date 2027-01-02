//! The managed dialogue runs the qualified native executable from ADE's package store.

use std::path::{Path, PathBuf};

use ade_platform::{Environment, HostOs, host_os};
use serde_json::json;

use crate::{
    ipc::error,
    runtime_packages::{Failure, NpmPackage, Store},
    supervisor::Service,
    wire::common::{Error, ErrorCode},
};

use super::launch::detect_version;

/// A new version goes into `.github/workflows/claude-real.yml` as well, with its hash: the case of
/// the dialogue at its limit runs there on this build alone.
const QUALIFIED_VERSION: &str = include_str!("../../../runtime/claude-managed-version.txt");

/// The Claude Code that managed dialogue runs, whatever else is installed.
pub(crate) fn version() -> &'static str {
    QUALIFIED_VERSION.trim()
}

/// The qualified platform dependency of this machine (adapters.md 13.6). Windows has none.
fn pin() -> Option<NpmPackage<'static>> {
    let native = match (host_os(), std::env::consts::ARCH) {
        (HostOs::Linux, "x86_64") => "@anthropic-ai/claude-code-linux-x64",
        (HostOs::Linux, "aarch64") => "@anthropic-ai/claude-code-linux-arm64",
        // Mac-3: qualified for macOS on both architectures.
        (HostOs::Macos, "x86_64") => "@anthropic-ai/claude-code-darwin-x64",
        (HostOs::Macos, "aarch64") => "@anthropic-ai/claude-code-darwin-arm64",
        _ => return None,
    };
    Some(NpmPackage {
        runtime: "claude-code",
        version: QUALIFIED_VERSION.trim(),
        name: "@anthropic-ai/claude-code",
        native,
        executable: Path::new("package/claude"),
    })
}

/// Called before taking project role and repository locks.
pub(crate) fn prepare(service: &Service) -> Result<(), Error<ErrorCode>> {
    let pin = pin().ok_or_else(|| package_error(Failure::Unqualified))?;
    let runtime = service
        .runtime_handle
        .get()
        .ok_or_else(|| package_error(Failure::Download))?;
    let store = Store::new(&service.platform);
    #[cfg(any(test, feature = "test-loopback"))]
    if let Some(registry) = service.claude_test_registry.get() {
        return store
            .ensure_npm_from(runtime, &pin, registry)
            .map(|_| ())
            .map_err(package_error);
    }
    store
        .ensure_npm(runtime, &pin)
        .map(|_| ())
        .map_err(package_error)
}

/// The download of one attempt to start an agent. All accounts run the same package, so an attempt
/// asks for it once, however many accounts it looks at.
#[derive(Clone, Copy, Default)]
pub(crate) struct Fetch {
    asked: bool,
}

impl Fetch {
    /// Whether the package has come now.
    pub(crate) fn once(&mut self, service: &Service) -> bool {
        !std::mem::replace(&mut self.asked, true) && prepare(service).is_ok()
    }

    /// A hand-over of the same attempt has failed, perhaps at its own download.
    pub(crate) fn handover_failed(&mut self, cause: &Error<ErrorCode>) {
        let reason = cause.details.get("reason");
        self.asked |= reason.is_some_and(|reason| reason == "package_unavailable");
    }
}

/// Whether a launch finds its package without `prepare`.
pub(crate) fn is_there(service: &Service) -> bool {
    pin().is_some_and(|pin| Store::new(&service.platform).cached_npm(&pin).is_ok())
}

/// Whether `prepare` has a package to download: a machine that has none is refused at once.
pub(crate) fn needs_download(service: &Service) -> bool {
    pin().is_some() && !is_there(service)
}

/// A launch was refused only because its package is not there, and `prepare` can fetch it.
pub(crate) fn is_missing(refused: &Error<ErrorCode>) -> bool {
    let failure = refused.details.get("failure");
    failure.is_some_and(|failure| failure["code"] == "package_missing")
}

/// Launch planning can hold project locks, so this only uses a cached package.
pub(super) fn launch_program(
    service: &Service,
    cwd: &Path,
    env: &Environment,
) -> Result<(PathBuf, Option<String>), Error<ErrorCode>> {
    let pin = pin().ok_or_else(|| package_error(Failure::Unqualified))?;
    let program = Store::new(&service.platform)
        .cached_npm(&pin)
        .map_err(package_error)?;
    let version = detect_version(&service.platform, &program, cwd, env);
    check_launch_version(version.as_deref())?;
    Ok((program, version))
}

pub(crate) fn check_launch_version(version: Option<&str>) -> Result<(), Error<ErrorCode>> {
    let installed = version.and_then(|value| value.split_whitespace().next());
    if installed != Some(QUALIFIED_VERSION.trim()) {
        return Err(client_version_error(installed));
    }
    Ok(())
}

fn client_version_error(installed: Option<&str>) -> Error<ErrorCode> {
    error(
        ErrorCode::Unsupported,
        "This Claude Code build has not been qualified for managed dialogue",
        false,
        json!({
            "what": "managed_dialogue",
            "reason": "client_version",
            "installed_version": installed,
            "supported_version": QUALIFIED_VERSION.trim(),
        }),
    )
}

fn package_error(failure: Failure) -> Error<ErrorCode> {
    if failure == Failure::Unqualified {
        return client_version_error(None);
    }
    error(
        ErrorCode::Unavailable,
        "Could not prepare the managed Claude Code package",
        matches!(
            failure,
            Failure::Busy | Failure::Download | Failure::PackageMissing
        ),
        json!({"what": "managed_dialogue", "reason": "package_unavailable", "failure": failure}),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        fs,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    use ade_platform::{PtySize, fake};
    use serde_json::Value;
    use tokio::runtime::Handle;
    use uuid::Uuid;

    use super::*;
    use crate::{
        agents::{
            claude::{LaunchAccount, LaunchPlan, LaunchRequest},
            managed::{Queue, Runtime},
        },
        pty::Manager,
        runtime_packages::tests::{install_npm_fixture, npm_platform},
        store::{AccountRecord, Change, Store as Database},
        supervisor::timestamp,
        wire::{
            accounts::{
                Account, AccountHome, AccountKind, AccountOverage, HomeLocation, HomeOrigin,
                HomeState, Projection, ResolveArgs,
            },
            agents::{AccountClient, AdapterNote, DialogueTurnAction, ManagedTurnState},
        },
    };

    /// The platform dependency the qualification recorded for this machine (adapters.md 13.6),
    /// written apart from `pin`, so a changed row has to change here as well.
    pub(crate) fn qualified_native() -> Option<&'static str> {
        match (host_os(), std::env::consts::ARCH) {
            (HostOs::Linux, "x86_64") => Some("@anthropic-ai/claude-code-linux-x64"),
            (HostOs::Linux, "aarch64") => Some("@anthropic-ai/claude-code-linux-arm64"),
            (HostOs::Macos, "x86_64") => Some("@anthropic-ai/claude-code-darwin-x64"),
            (HostOs::Macos, "aarch64") => Some("@anthropic-ai/claude-code-darwin-arm64"),
            _ => None,
        }
    }

    // Mac-3: on macOS the pin names the darwin build of the machine's architecture, as on Linux
    // the linux build; only Windows has no managed package.
    #[test]
    fn the_managed_package_is_the_qualified_native_build_of_this_machine() {
        let pin = pin();
        assert_eq!(pin.as_ref().map(|pin| pin.native), qualified_native());
        if matches!(host_os(), HostOs::Linux | HostOs::Macos) {
            let pin = pin.expect("a managed package on Linux and macOS");
            assert_eq!(pin.runtime, "claude-code");
            assert_eq!(pin.name, "@anthropic-ai/claude-code");
            assert_eq!(pin.version, QUALIFIED_VERSION.trim());
            assert_eq!(pin.executable, Path::new("package/claude"));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_newer_path_claude_does_not_supply_the_managed_composer() {
        let Some(pin) = pin() else {
            ade_platform::fixture_fs::left_out(
                "ADE-903: no qualified managed Claude package on this host",
            );
            return;
        };
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let (mut platform, machine) = fake::platform(fake::FakeConfig::new(&root)).unwrap();
        platform.machine_load = npm_platform(&root.join("native")).unwrap().machine_load;
        let installed = install_npm_fixture(&platform, &pin).await;

        let user_bin = root.join("bin");
        fs::create_dir(&user_bin).unwrap();
        let user_program = user_bin.join("claude");
        let user_calls = Arc::new(AtomicUsize::new(0));
        let user_calls_in_process = user_calls.clone();
        machine.register_program(
            &user_program,
            Arc::new(move |ctx, args| {
                assert_eq!(args, ["--version"]);
                user_calls_in_process.fetch_add(1, Ordering::Relaxed);
                ctx.write_out(b"999.0.0 (Claude Code)\n").unwrap();
            }),
        );
        let recording: Vec<Value> =
            include_str!("../../../tests/fixtures/claude/managed-stream.jsonl")
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
        let frame = |kind: &str| {
            recording
                .iter()
                .map(|record| &record["frame"])
                .find(|frame| frame["type"] == kind)
                .unwrap()
                .clone()
        };
        let initialized = frame("control_response");
        let completed = frame("result");
        let version = pin.version;
        machine.register_program(
            &installed,
            Arc::new(move |ctx, args| {
                if args == ["--version"] {
                    ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                        .unwrap();
                    return;
                }
                assert!(args.iter().any(|arg| arg == "--input-format"));
                let session = &args[1];
                let read = || {
                    let mut bytes = Vec::new();
                    while !bytes.ends_with(b"\n") {
                        let fake::Event::Input(chunk) =
                            ctx.next_event(true, Duration::from_secs(3)).unwrap()
                        else {
                            panic!("expected a Claude stream-json line");
                        };
                        bytes.extend(chunk);
                    }
                    serde_json::from_slice::<Value>(&bytes).unwrap()
                };
                let init = read();
                assert_eq!(init["request"]["subtype"], "initialize");
                let mut reply = initialized.clone();
                reply["response"]["request_id"] = init["request_id"].clone();
                reply["session_id"] = json!(session);
                ctx.write_out(format!("{reply}\n").as_bytes()).unwrap();
                let prompt = read();
                assert_eq!(prompt["message"]["content"], "Send from Dialogue");
                let mut reply = completed.clone();
                reply["session_id"] = json!(session);
                reply["user_message_uuid"] = prompt["uuid"].clone();
                ctx.write_out(format!("{reply}\n").as_bytes()).unwrap();
            }),
        );
        let home = root.join("account");
        fs::create_dir(&home).unwrap();
        let paths = platform.paths.as_ref();
        let canonical = paths.canonicalize(&home).unwrap();
        let cwd = paths.canonicalize(&root).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut database = Database::open(paths, &guard).unwrap();
        let account = Account {
            key: None,
            payer_ref: None,
            spending: None,
            id: Uuid::now_v7().to_string(),
            client: AccountClient::ClaudeCode,
            label: "Fixture".into(),
            kind: AccountKind::Subscription,
            limit_ceiling_percent: None,
            overage: AccountOverage::Unknown,
            extra_charges: None,
            antigravity_google_cloud: false,
            home: AccountHome {
                path: canonical.as_str().into(),
                canonical_path: Some(canonical.as_str().into()),
                location: HomeLocation::Elsewhere,
                origin: HomeOrigin::Adopted,
                state: HomeState::Ok,
                changed: false,
                signed_in_as: None,
            },
            is_default: true,
            sign_in: Default::default(),
            limits: None,
            ceiling: None,
            projection: Projection::None,
            projection_state: None,
            created_at: timestamp(0),
            updated_at: timestamp(0),
        };
        let resolve = ResolveArgs {
            client: account.client,
            account_id: Some(account.id.clone()),
            role_id: None,
            project_id: None,
        };
        database
            .apply(&[Change::PutAccount(&AccountRecord {
                account,
                file_id: paths.file_id(&home).unwrap(),
                canonical,
                limit_failure: None,
                charges: Default::default(),
                sole_writer_confirmed_at: None,
                created_at: 0,
                updated_at: 0,
                removed_at: None,
                profile_retired: false,
            })])
            .unwrap();
        let service = Service::new(
            platform,
            guard,
            cwd,
            crate::ipc::default_limits(),
            Manager::new(4096, 10, Duration::from_secs(1)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(database)));
        service.runtime_handle.set(Handle::current()).unwrap();
        let mut env = Environment::new();
        env.set("PATH", user_bin);
        let path_claude = service
            .platform
            .shells
            .resolve_program("claude".as_ref(), &env)
            .unwrap();
        assert_eq!(path_claude, user_program);
        assert!(
            detect_version(&service.platform, &path_claude, &root, &env)
                .unwrap()
                .starts_with("999.0.0 ")
        );
        let managed = tokio::task::block_in_place(|| {
            LaunchAccount::resolve(
                &service,
                &resolve,
                &root,
                &env,
                crate::accounts::gate::Gates::Skipped,
                true,
                None,
            )
            .unwrap()
        });
        assert_eq!(user_calls.load(Ordering::Relaxed), 1);
        assert_eq!(Some(&managed.account_id), resolve.account_id.as_ref());
        assert_eq!(managed.home.as_ref(), Some(&home));
        assert_eq!(managed.program, installed);

        let mut plan = LaunchPlan::build(
            LaunchRequest {
                terminal_id: "fixture-terminal",
                role_id: "fixture-role",
                generation: 1,
                cwd: &root,
                owner_home: service.platform.paths.home(),
                account: &managed,
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "Fixture role",
                forwarder: &root.join("ade-core"),
                generation_dir: &root.join("generation"),
            },
            env,
            0,
        )
        .unwrap();
        plan.use_managed_dialogue(None).unwrap();
        assert!(
            plan.generation
                .binding
                .notes
                .contains(&AdapterNote::ManagedDialogue)
        );
        let (child, mut runtime) = Runtime::spawn(
            &service.platform,
            &plan.spec,
            PtySize::new(80, 24, 0, 0).unwrap(),
            plan.generation.binding.session.id.unwrap(),
            root.join("queue.json"),
            Queue::default(),
            None,
        )
        .unwrap();
        let id = Uuid::from_u128(0x00000000000040008000000000000001);
        runtime
            .action(&DialogueTurnAction::Submit {
                id,
                text: "Send from Dialogue".into(),
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            runtime.tick(None, false).unwrap();
            let status = runtime
                .action(&DialogueTurnAction::Status { id: Some(id) })
                .unwrap();
            if status
                .submission
                .is_some_and(|turn| turn.state == ManagedTurnState::Complete)
            {
                break;
            }
            assert!(Instant::now() < deadline, "managed turn did not complete");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        child.tree.wait(Duration::from_secs(1)).unwrap().unwrap();
        assert_eq!(user_calls.load(Ordering::Relaxed), 1);
    }
}
