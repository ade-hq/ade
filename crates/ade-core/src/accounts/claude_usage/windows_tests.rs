use std::{fs, sync::Arc};

use ade_platform::{
    BaseEnvironment, PlatformError, ShellInfo, Shells,
    fake::{self, FakeConfig},
};

use super::*;
use crate::{
    clients::start,
    usage::fixture::{AccountSpec, Fixture},
};

const ACCOUNT: &str = "0198c000-0000-7000-8000-0000000000c1";
const WAIT: Duration = Duration::from_secs(15);

struct ProbeShells {
    inner: Arc<dyn Shells>,
    program: PathBuf,
    program_files: Option<PathBuf>,
    registry_policy: bool,
}

impl Shells for ProbeShells {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.inner.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.inner.available()
    }

    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        let mut base = self.inner.base_environment(refresh)?;
        base.env.remove(OsStr::new("ProgramFiles"));
        base.env.set("SystemRoot", r"X:\fixture-profile");
        if let Some(path) = &self.program_files {
            base.env.set("ProgramFiles", path.as_os_str());
        }
        Ok(base)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        if name == OsStr::new("claude") {
            Ok(self.program.clone())
        } else {
            self.inner.resolve_program(name, env)
        }
    }

    fn claude_registry_policy_seen(&self) -> bool {
        self.registry_policy
    }
}

fn row() -> (Fixture, AccountRecord) {
    let fixture = Fixture::new();
    fixture.account(AccountSpec::new(ACCOUNT, AccountClient::ClaudeCode, now()));
    let row = fixture.with(|store| store.account(ACCOUNT).unwrap().unwrap());
    (fixture, row)
}

fn install_shells(platform: &mut Platform, program: PathBuf) {
    fs::create_dir_all(platform.paths.home()).unwrap();
    platform.shells = Arc::new(ProbeShells {
        inner: Arc::clone(&platform.shells),
        program,
        program_files: Some(platform.paths.dirs().data.join("ProgramFiles")),
        registry_policy: false,
    });
}

#[test]
fn the_windows_usage_probe_supplies_system_root_to_version_and_question() {
    if host_os() != HostOs::Windows {
        return;
    }
    let (_fixture, row) = row();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, machine) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let program = root.path().join("claude.exe");
    fs::write(&program, b"fixture").unwrap();
    let (log, seen) = std::sync::mpsc::channel();
    machine.register_program(
        &program,
        Arc::new(move |ctx, args| {
            assert_eq!(args, ["--version"]);
            log.send(
                ctx.environment()
                    .get(OsStr::new("SystemRoot"))
                    .map(OsStr::to_owned),
            )
            .unwrap();
            ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
        }),
    );
    install_shells(&mut platform, program);
    let expected = std::env::var_os("SystemRoot").expect("hosted Windows SystemRoot");
    let question = prepare(&platform, &row, WAIT).unwrap();
    assert_eq!(seen.try_recv().unwrap().as_ref(), Some(&expected));
    assert_eq!(
        question.spec.env.get(OsStr::new("SystemRoot")),
        Some(expected.as_os_str())
    );
}

#[test]
fn the_windows_usage_probe_refuses_to_ask_without_system_root() {
    if host_os() != HostOs::Windows {
        return;
    }
    let (_fixture, row) = row();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    install_shells(&mut platform, root.path().join("claude.exe"));

    // The profile has its own SystemRoot, but the short environment takes the core's value.
    for missing in [None, Some(OsString::new())] {
        let result = prepare_with_system_root(&platform, &row, WAIT, || missing);
        assert_eq!(result.err(), Some(UsageNoneWhy::ClaudePlatformUnsupported));
    }
}

#[test]
fn the_windows_npm_usage_probe_keeps_inline_settings_after_expansion() {
    if host_os() != HostOs::Windows {
        return;
    }
    let (_fixture, row) = row();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, machine) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let prefix = root.path().join("npm with spaces");
    let package = prefix.join("node_modules/@anthropic-ai/claude-code");
    fs::create_dir_all(&package).unwrap();
    let launcher = prefix.join("claude.cmd");
    fs::write(&launcher, "@echo off\r\nexit /b 9\r\n").unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"@anthropic-ai/claude-code","bin":{"claude":"claude.exe"}}"#,
    )
    .unwrap();
    let program = package.join("claude.exe");
    fs::write(&program, b"MZ").unwrap();
    machine.register_program(
        &program,
        Arc::new(|ctx, args| {
            assert_eq!(args, ["--version"]);
            ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
        }),
    );
    install_shells(&mut platform, launcher.clone());

    let question = prepare(&platform, &row, WAIT).unwrap();
    assert_eq!(
        question.spec.program,
        platform.paths.canonicalize(&launcher).unwrap().as_path()
    );
    let expanded = start::expand(&platform, &question.spec).unwrap();
    assert_eq!(
        platform.paths.canonicalize(&expanded.program).unwrap(),
        platform.paths.canonicalize(&program).unwrap()
    );
    assert!(!start::through_cmd(&platform, &expanded));
    let settings = expanded
        .args
        .iter()
        .position(|arg| arg == "--settings")
        .unwrap();
    assert_eq!(expanded.args[settings + 1], r#"{"disableAllHooks":true}"#);
    assert_eq!(expanded.args[settings + 2], "--strict-mcp-config");
}

#[test]
fn windows_usage_eligibility_applies_policy_before_enabling_the_probe() {
    if host_os() != HostOs::Windows {
        return;
    }
    let (_fixture, row) = row();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let program = root.path().join("claude.exe");
    install_shells(&mut platform, program.clone());
    assert_eq!(policy_unaskable(&platform, &row), None);
    assert_eq!(
        unaskable(&platform, &row),
        Some(UsageNoneWhy::ClaudePlatformUnsupported)
    );

    // The platform maps both presence and read denial to true (ADE-863).
    for (program_files, registry_policy) in [
        (Some(root.path().join("ProgramFiles")), true),
        (None, false),
    ] {
        platform.shells = Arc::new(ProbeShells {
            inner: Arc::clone(&platform.shells),
            program: program.clone(),
            program_files,
            registry_policy,
        });
        assert_eq!(
            policy_unaskable(&platform, &row),
            Some(UsageNoneWhy::ProbeNotEligible)
        );
    }
}

#[test]
fn windows_policy_checks_both_machine_locations_and_requires_absolute_program_files() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile-program-files");
    let documented = root.path().join("documented-program-files/ClaudeCode");
    let home = root.path().join("account");
    let managed = || windows_policy_seen(&home, Some(&profile), &documented);
    assert!(!managed());
    for directory in [profile.join("ClaudeCode"), documented.clone()] {
        fs::create_dir_all(&directory).unwrap();
        let file = directory.join("managed-settings.json");
        fs::write(&file, b"{}").unwrap();
        assert!(managed(), "{}", directory.display());
        fs::remove_file(file).unwrap();
        assert!(!managed());
    }
    for invalid in [None, Some(Path::new("")), Some(Path::new("relative"))] {
        assert!(windows_policy_seen(&home, invalid, &documented));
    }
}

#[test]
fn only_an_absent_policy_is_reused_for_the_same_folder() {
    let (fixture, mut row) = row();
    let cache = PolicyCache::default();
    for _ in 0..2 {
        assert!(cache.read(&row, || true));
    }
    assert!(!cache.read(&row, || false));
    for _ in 0..3 {
        assert!(!cache.read(&row, || panic!("cached absence was not reused")));
    }
    let home = row.canonical.as_path().to_owned();
    let replacement = home.with_extension("replacement");
    fs::create_dir(&replacement).unwrap();
    row.file_id = fixture
        .service
        .platform
        .paths
        .file_id(&replacement)
        .unwrap();
    assert!(cache.read(&row, || true));
    assert!(!cache.read(&row, || false));
    cache
        .absent
        .lock()
        .unwrap()
        .get_mut(&row.canonical)
        .unwrap()
        .1 = Instant::now() - Duration::from_secs(65);
    assert!(cache.read(&row, || true));
}

#[test]
fn windows_usage_uses_the_ade_profile_for_the_clients_default_home() {
    use crate::wire::accounts::HomeLocation;

    if host_os() != HostOs::Windows {
        return;
    }
    let (_fixture, mut row) = row();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, machine) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let program = root.path().join("claude.exe");
    fs::write(&program, b"fixture").unwrap();
    let (log, seen) = std::sync::mpsc::channel();
    machine.register_program(
        &program,
        Arc::new(move |ctx, args| {
            assert_eq!(args, ["--version"]);
            log.send(ctx.environment().clone()).unwrap();
            ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
        }),
    );
    install_shells(&mut platform, program);
    let home = platform.paths.home();
    let default = home.join(".claude");
    fs::create_dir(&default).unwrap();
    row.canonical = platform.paths.canonicalize(&default).unwrap();
    row.file_id = platform.paths.file_id(&default).unwrap();
    row.account.home.location = HomeLocation::ClientDefault;

    let question = prepare(&platform, &row, WAIT).unwrap();
    let app_data = home.join("AppData");
    let local = app_data.join("Local");
    for env in [seen.try_recv().unwrap(), question.spec.env] {
        for (name, path) in [
            ("USERPROFILE", home.to_owned()),
            ("APPDATA", app_data.join("Roaming")),
            ("LOCALAPPDATA", local.clone()),
            ("TEMP", local.join("Temp")),
            ("TMP", local.join("Temp")),
        ] {
            assert_eq!(env.get(OsStr::new(name)), Some(path.as_os_str()), "{name}");
        }
        assert!(env.get(OsStr::new("CLAUDE_CONFIG_DIR")).is_none());
    }
}

/// Observe the same store that a strict reader must release before reading the profile.
struct ObservedPolicy {
    inner: Arc<dyn Shells>,
    store: Arc<Mutex<crate::store::Store>>,
    reads: Arc<std::sync::atomic::AtomicUsize>,
}

impl Shells for ObservedPolicy {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.inner.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.inner.available()
    }

    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        self.inner.base_environment(refresh)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        self.inner.resolve_program(name, env)
    }

    fn claude_registry_policy_seen(&self) -> bool {
        assert!(
            self.store.try_lock().is_ok(),
            "the policy read holds the store"
        );
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.claude_registry_policy_seen()
    }
}

#[test]
fn windows_policy_views_reuse_absence_and_strict_reads_release_the_store() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    assert_eq!(host_os(), HostOs::Windows);
    let (fixture, row) = row();
    let store = fixture.service.store_handle().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    platform.shells = Arc::new(ObservedPolicy {
        inner: Arc::clone(&platform.shells),
        store: store.clone(),
        reads: reads.clone(),
    });
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root_path = platform.paths.canonicalize(root.path()).unwrap();
    let service = crate::supervisor::Service::new(
        platform,
        guard,
        root_path,
        crate::ipc::default_limits(),
        crate::pty::Manager::new(2_097_152, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    let cache = PolicyCache::default();
    for _ in 0..5 {
        assert!(!cache.policy_seen(&service.platform, &row));
    }
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    for expected in [2, 3] {
        assert!(
            service
                .read_model_policy(&store, [ACCOUNT])
                .unwrap()
                .is_some()
        );
        assert_eq!(reads.load(Ordering::Relaxed), expected);
    }
}
