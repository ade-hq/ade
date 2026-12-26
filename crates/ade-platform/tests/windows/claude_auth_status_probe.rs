#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    windows::run();
}

#[cfg(windows)]
mod windows {
    use std::{
        env,
        ffi::OsStr,
        fs,
        io::Read,
        net::{SocketAddr, TcpStream},
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    use ade_platform::{
        EnvSource, ExitStatus, LaunchSpec, PipedStdio, Platform, PlatformConfig, Signal, native,
    };
    use serde_json::Value;

    const WAIT: Duration = Duration::from_secs(15);
    const LIMIT: usize = 32 * 1024;

    fn status(platform: &Platform, program: &Path, home: &Path, with_root: bool) {
        fs::create_dir_all(home).unwrap();
        let home = platform.paths.canonicalize(home).unwrap();
        let base = platform.shells.base_environment(false).unwrap();
        assert!(matches!(base.source, EnvSource::UserProfileBlock));
        let mut env = base.env;
        assert!(env.get(OsStr::new("SystemRoot")).is_some());
        env.set("CLAUDE_CONFIG_DIR", home.as_path().as_os_str());
        for name in [
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "ANTHROPIC_PROFILE",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
        ] {
            env.remove(OsStr::new(name));
        }
        if !with_root {
            env.remove(OsStr::new("SystemRoot"));
        }
        let spec = LaunchSpec {
            program: program.to_owned(),
            args: vec!["auth".into(), "status".into()],
            cwd: home.as_path().to_owned(),
            env,
            tag: format!("account.check_sign_in:ade-473-status-{with_root}"),
            sandbox: None,
        };
        let Ok(mut child) = platform.processes.spawn_piped(
            &spec,
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: false,
            },
        ) else {
            println!("ADE-473 auth_status system_root={with_root} spawned=false");
            return;
        };
        let stdout = child.stdout.take().expect("stdout");
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .take((LIMIT + 1) as u64)
                .read_to_end(&mut bytes)
                .ok()?;
            (bytes.len() <= LIMIT).then_some(bytes)
        });
        let exit = child.tree.wait(WAIT).unwrap();
        child
            .tree
            .stop(Signal::Terminate, Duration::from_secs(2))
            .unwrap();
        let json = reader
            .join()
            .unwrap()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let fields = ["configDirectory", "authMethod", "loginExpiresAt"];
        let present: Vec<_> = fields
            .into_iter()
            .filter(|field| json.as_ref().is_some_and(|json| json.get(field).is_some()))
            .collect();
        let canonical_home = json
            .as_ref()
            .and_then(|json| json.get("configDirectory")?.as_str())
            .and_then(|directory| platform.paths.canonicalize(Path::new(directory)).ok())
            .is_some_and(|reported| reported == home);
        let method = match json
            .as_ref()
            .and_then(|json| json.get("authMethod")?.as_str())
        {
            Some(
                method @ ("none" | "claude.ai" | "oauth_token" | "api_key" | "api_key_helper"
                | "third_party"),
            ) => method,
            Some(_) => "other",
            None => "absent",
        };
        let code = match &exit {
            Some(ExitStatus::WindowsCode { code }) => Some(*code),
            _ => None,
        };
        println!(
            "ADE-473 auth_status system_root={with_root} spawned=true exited_on_own={} code={code:?} json={} fields={} authMethod={method} canonical_home={canonical_home}",
            exit.is_some(),
            json.is_some(),
            present.join(","),
        );
    }

    // Mirrors the eligible ADE-473 path through home_state, probe_policy_seen and policy_seen.
    fn check_policy(platform: &Platform, home: &Path) -> bool {
        if !home.is_dir() {
            return true;
        }
        let base = platform.shells.base_environment(false).unwrap();
        if platform.shells.claude_registry_policy_seen() {
            return true;
        }
        let Some(program_files) = base.env.get(OsStr::new("ProgramFiles")) else {
            return true;
        };
        let machine = Path::new(program_files).join("ClaudeCode");
        ![
            machine.join("managed-settings.json"),
            machine.join("managed-settings.d"),
            machine.join("managed-mcp.json"),
            home.join("remote-settings.json"),
            home.join("remote-settings-consent.json"),
        ]
        .iter()
        .all(|path| matches!(path.try_exists(), Ok(false)))
    }

    fn measure_policy(platform: &Platform, home: &Path) {
        fs::create_dir_all(home).unwrap();
        let mut micros = Vec::with_capacity(101);
        let mut seen = 0;
        for _ in 0..101 {
            let start = Instant::now();
            seen += usize::from(check_policy(platform, home));
            micros.push(start.elapsed().as_micros());
        }
        let first = micros[0];
        micros.sort_unstable();
        println!(
            "ADE-473 policy_path samples=101 seen={seen} first_us={first} median_us={} p95_us={} max_us={}",
            micros[50], micros[95], micros[100],
        );
    }

    pub(super) fn run() {
        let mut args = env::args().skip(1);
        if args.next().as_deref() == Some("--connect-probe") {
            let address: SocketAddr = args.next().unwrap().parse().unwrap();
            let connected = TcpStream::connect_timeout(&address, Duration::from_secs(3)).is_ok();
            std::process::exit(if connected { 0 } else { 4 });
        }

        assert_eq!(env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(env::var("ADE_473_NETWORK_PROVED").as_deref(), Ok("1"));
        let root = PathBuf::from(env::var_os("ADE_473_ROOT").unwrap());
        let runner = PathBuf::from(env::var_os("RUNNER_TEMP").unwrap());
        let exe = root.join("program/claude.exe");
        assert!(
            root.canonicalize()
                .unwrap()
                .starts_with(runner.canonicalize().unwrap())
        );
        assert!(exe.is_file());
        let platform = native(PlatformConfig {
            root_override: Some(root.join("platform")),
            instance_suffix: Some("ade473auth".into()),
            ..PlatformConfig::default()
        })
        .unwrap();
        measure_policy(&platform, &root.join("policy").join(".claude"));
        status(&platform, &exe, &root.join("full").join(".claude"), true);
        status(
            &platform,
            &exe,
            &root.join("missing").join(".claude"),
            false,
        );
    }
}
