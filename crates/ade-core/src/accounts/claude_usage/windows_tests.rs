use std::{fs, sync::Arc};

use ade_platform::{
    BaseEnvironment, PlatformError, ShellInfo, Shells,
    fake::{self, FakeConfig},
};

use super::*;
use crate::{
    clients::start,
    supervisor::Service,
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

fn probe_service(fixture: &Fixture, platform: Platform, root: &Path) -> Service {
    let guard = platform.lifetime.acquire_instance().unwrap();
    let root = platform.paths.canonicalize(root).unwrap();
    let service = Service::new(
        platform,
        guard,
        root,
        crate::ipc::default_limits(),
        crate::pty::Manager::new(2_097_152, 1000, Duration::from_secs(3)),
    )
    .unwrap();
    *service.store.write().unwrap() = fixture.service.store_handle();
    service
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

#[test]
fn windows_policy_read_clears_kept_absence_without_throttling_a_manual_start() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::{
        accounts::gate::Gates,
        claude_answers,
        store::account_plan::{AccountPlan, AccountPlanEntry},
        wire::accounts::AccountProjectEntry,
    };

    if host_os() != HostOs::Windows {
        return;
    }
    let (fixture, row) = row();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, machine) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let program = root.path().join("claude.exe");
    fs::write(&program, b"fixture").unwrap();
    let launches = Arc::new(AtomicUsize::new(0));
    let questions = Arc::new(AtomicUsize::new(0));
    let (launched, asked) = (launches.clone(), questions.clone());
    machine.register_program(
        &program,
        Arc::new(move |ctx, args| {
            launched.fetch_add(1, Ordering::SeqCst);
            if args == ["--version"] {
                ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
            } else {
                assert!(claude_answers::asked(&args), "{args:?}");
                asked.fetch_add(1, Ordering::SeqCst);
                claude_answers::numbers(&ctx);
            }
        }),
    );
    install_shells(&mut platform, program);
    let service = probe_service(&fixture, platform, root.path());
    let project = "policy-refresh";
    fixture.project(project, now(), false);
    {
        let store = fixture.service.store_handle().unwrap();
        store
            .lock()
            .unwrap()
            .replace_account_plan(
                project,
                0,
                AccountPlan {
                    allowed: vec![AccountPlanEntry {
                        account: AccountProjectEntry {
                            account_id: ACCOUNT.into(),
                            client: Some(AccountClient::ClaudeCode),
                            spend_cap: None,
                        },
                        limit_share_percent: None,
                        five_hour_share_percent: None,
                    }],
                    ..AccountPlan::default()
                },
            )
            .unwrap();
    }

    let cache = &service.accounts.limits.claude_policy;
    let since = Instant::now();
    assert_eq!(
        cache.refresh_view(&row, || {
            probe_policy_seen(&service.platform, row.canonical.as_path())
        }),
        Some(false)
    );
    assert!(cache.kept_absence(&row));

    let policy = row.canonical.as_path().join("remote-settings.json");
    fs::write(&policy, "{}").unwrap();
    service.read_account_limits(ACCOUNT).unwrap();
    assert!(!cache.kept_absence(&row));
    assert_eq!(cache.shown(&row), Some(true));
    assert_eq!(launches.load(Ordering::SeqCst), 0);
    fixture.with(|store| {
        let row = store.account(ACCOUNT).unwrap().unwrap();
        assert_eq!(row.limit_failure, None);
        assert!(row.account.limits.is_none());
        assert!(
            crate::accounts::gate::asked_refusal(
                &service.platform,
                &service.accounts.limits,
                store,
                &row,
                Some(project),
                now(),
                None,
            )
            .unwrap()
            .is_none()
        );
    });
    service
        .check_gates_on(ACCOUNT, Some(project), None, Gates::Asked)
        .unwrap();
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    fs::remove_file(policy).unwrap();
    service
        .check_gates_on(ACCOUNT, Some(project), None, Gates::Asked)
        .unwrap();
    assert_eq!(cache.shown(&row), Some(false));
    assert!(!cache.kept_absence(&row));
    assert_eq!(
        questions.load(Ordering::SeqCst),
        usize::from(WINDOWS_PROBE_ENABLED)
    );
    assert!(since.elapsed() < Duration::from_secs(60));
}

#[test]
fn views_keep_the_last_answer_while_their_policy_refreshes() {
    use std::sync::mpsc;

    let (_fixture, account) = row();
    let (_other_fixture, other) = row();
    let (account, other) = (&account, &other);
    for previous in [None, Some(false)] {
        let cache = &PolicyCache::default();
        if previous.is_some() {
            assert_eq!(cache.refresh_view(account, || false), previous);
            cache.absent.lock().unwrap().clear();
        }
        let (started, at_read) = mpsc::channel();
        let (finish, continue_read) = mpsc::channel();
        std::thread::scope(move |workers| {
            let first = workers.spawn(move || {
                cache.refresh_view(account, || {
                    started.send(()).unwrap();
                    continue_read.recv_timeout(WAIT).unwrap();
                    false
                })
            });
            at_read.recv_timeout(WAIT).unwrap();
            assert_eq!(cache.shown(account), previous);
            assert_eq!(
                view_refusal(account, || cache.shown(account)),
                platform_refusal(account)
            );
            assert_eq!(
                cache.refresh_view(account, || panic!("a second view read its policy")),
                previous
            );
            assert_eq!(cache.refresh_view(other, || false), Some(false));

            cache.record_road(account, cache.begin_read(), Some(true));
            assert_eq!(cache.shown(account), Some(true));
            assert_eq!(
                view_refusal(account, || cache.shown(account)),
                platform_refusal(account).or(Some(UsageNoneWhy::ProbeNotEligible))
            );
            assert_eq!(
                cache.refresh_view(account, || panic!("a second view read its policy")),
                Some(true)
            );
            finish.send(()).unwrap();
            assert_eq!(first.join().unwrap(), Some(true));
        });
        assert!(!cache.kept_absence(account));
    }
}

#[test]
fn a_policy_view_reads_again_after_its_reader_panics() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let (_fixture, row) = row();
    let cache = PolicyCache::default();
    assert_eq!(cache.refresh_view(&row, || false), Some(false));
    cache.absent.lock().unwrap().clear();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        cache.refresh_view(&row, || panic!("policy read panicked"));
    }));
    assert!(failed.is_err());
    assert!(!cache.kept_absence(&row));
    let shown_after_panic = cache.shown(&row);
    assert_eq!(cache.refresh_view(&row, || true), Some(true));
    assert_eq!(shown_after_panic, None);
}

#[test]
fn an_older_road_cannot_replace_a_policy_view() {
    let (_fixture, row) = row();
    let cache = PolicyCache::default();
    let road = cache.begin_read();
    assert_eq!(cache.refresh_view(&row, || false), Some(false));
    cache.record_road(&row, road, Some(true));
    assert_eq!(cache.shown(&row), Some(false));
    assert!(cache.kept_absence(&row));
}

#[test]
fn a_road_that_sees_policy_removed_wins_over_an_older_view() {
    use std::sync::mpsc;

    let (_fixture, row) = row();
    let cache = &PolicyCache::default();
    assert_eq!(cache.refresh_view(&row, || true), Some(true));
    let (started, at_read) = mpsc::channel();
    let (finish, continue_read) = mpsc::channel();
    let row = &row;
    std::thread::scope(move |workers| {
        let first = workers.spawn(move || {
            cache.refresh_view(row, || {
                started.send(()).unwrap();
                continue_read.recv_timeout(WAIT).unwrap();
                true
            })
        });
        at_read.recv_timeout(WAIT).unwrap();
        cache.record_road(row, cache.begin_read(), Some(false));
        assert_eq!(cache.shown(row), Some(false));
        finish.send(()).unwrap();
        assert_eq!(first.join().unwrap(), Some(false));
        assert!(!cache.kept_absence(row));
    });
}

#[test]
fn a_refused_claude_plan_does_not_read_policy() {
    let (_fixture, mut row) = row();
    row.limit_failure = Some((UsageNoneWhy::ClaudePlanUnsupported, now()));
    assert_eq!(
        policy_unaskable_with(&row, || panic!("a refused plan read policy")),
        Some(UsageNoneWhy::ClaudePlanUnsupported)
    );
}

#[test]
fn windows_terminal_models_never_read_policy_with_the_store_locked() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use crate::{
        accounts::gate::{StartOn, Unsure},
        store::Store,
        usage::fixture::{reading, window},
        wire::accounts::LimitVerdict,
    };

    if host_os() != HostOs::Windows {
        return;
    }

    struct WatchPolicyRead {
        inner: Arc<dyn Shells>,
        store: Arc<Mutex<Store>>,
    }

    impl Shells for WatchPolicyRead {
        fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
            self.inner.default_shell()
        }

        fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
            self.inner.available()
        }

        fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
            self.inner.base_environment(refresh)
        }

        fn resolve_program(
            &self,
            name: &OsStr,
            env: &Environment,
        ) -> Result<PathBuf, PlatformError> {
            self.inner.resolve_program(name, env)
        }

        fn claude_registry_policy_seen(&self) -> bool {
            let _store = self
                .store
                .try_lock()
                .expect("policy reader entered a locked store");
            false
        }
    }

    let fixture = Fixture::new();
    let at = now();
    let mut account = AccountSpec::new(ACCOUNT, AccountClient::ClaudeCode, at);
    let mut week = window("seven_day_scoped.1", Some(20.0), Some(at + 60_000));
    week.model = Some("Fable".into());
    account.reading = Some(reading(
        LimitSource::ClaudeStatusline,
        at,
        LimitVerdict::Room,
        vec![week],
    ));
    fixture.account(account);
    let store = fixture.service.store_handle().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (mut platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    platform.shells = Arc::new(WatchPolicyRead {
        inner: platform.shells,
        store: store.clone(),
    });
    let service = probe_service(&fixture, platform, root.path());
    let store = store.lock().unwrap();
    let start = StartOn::of_project(None, Unsure::Passes);
    let running = catch_unwind(AssertUnwindSafe(|| {
        service.agent_limit_models(&store, ACCOUNT, &start, Some("fable"))
    }));
    let session = catch_unwind(AssertUnwindSafe(|| {
        service.session_limit_models(&store, ACCOUNT, "fable")
    }));
    assert!(
        running.is_ok() && session.is_ok(),
        "policy reader entered a locked store: agent={}, session={}",
        running.is_err(),
        session.is_err()
    );
    assert_eq!(running.unwrap().unwrap(), ["Fable"]);
    assert_eq!(session.unwrap().unwrap(), ["Fable"]);
}
