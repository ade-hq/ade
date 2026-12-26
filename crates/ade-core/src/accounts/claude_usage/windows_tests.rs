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
            0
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
            0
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
