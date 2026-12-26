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
        time::Duration,
    };

    use ade_platform::{
        Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, PlatformConfig, Signal, native,
    };
    use serde_json::Value;

    const WAIT: Duration = Duration::from_secs(15);
    const LIMIT: usize = 32 * 1024;

    fn status(platform: &Platform, program: &Path, home: &Path, default: bool, profile: bool) {
        fs::create_dir_all(home).unwrap();
        let owner = platform.paths.home();
        let roaming = owner.join("AppData/Roaming");
        let local = owner.join("AppData/Local");
        let temp = local.join("Temp");
        fs::create_dir_all(&roaming).unwrap();
        fs::create_dir_all(&temp).unwrap();
        let home = platform.paths.canonicalize(home).unwrap();
        let base = platform.shells.base_environment(false).unwrap();
        let mut env = Environment::new();
        env.set("SystemRoot", std::env::var_os("SystemRoot").unwrap());
        env.set("PATH", base.env.get(OsStr::new("PATH")).unwrap());
        env.set("HOME", owner.as_os_str());
        env.set("LANG", "C.UTF-8");
        env.set("CI", "1");
        if profile {
            env.set("USERPROFILE", owner.as_os_str());
            env.set("APPDATA", roaming.as_os_str());
            env.set("LOCALAPPDATA", local.as_os_str());
            env.set("TEMP", temp.as_os_str());
            env.set("TMP", temp.as_os_str());
        }
        for name in [
            "DISABLE_AUTOUPDATER",
            "DISABLE_TELEMETRY",
            "DISABLE_ERROR_REPORTING",
        ] {
            env.set(name, "1");
        }
        env.set("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1");
        env.set("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
        if !default {
            env.set("CLAUDE_CONFIG_DIR", home.as_path().as_os_str());
        }
        let spec = LaunchSpec {
            program: program.to_owned(),
            args: vec!["auth".into(), "status".into()],
            cwd: platform.paths.empty_dir().unwrap(),
            env,
            tag: format!("account.check_sign_in:ade-473-status-{default}-{profile}"),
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
            println!("ADE-473 auth_status default={default} profile={profile} spawned=false");
            assert!(!profile, "the prepared profile could not run auth status");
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
            "ADE-473 auth_status default={default} profile={profile} spawned=true exited_on_own={} code={code:?} json={} fields={} authMethod={method} canonical_home={canonical_home}",
            exit.is_some(),
            json.is_some(),
            present.join(","),
        );
        if profile {
            assert!(canonical_home, "the client resolved a different profile");
            assert_eq!(code, Some(1));
            assert_eq!(method, "none");
        }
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
        let runner_home = PathBuf::from(env::var_os("USERPROFILE").unwrap());
        assert!(!runner_home.join(".claude").try_exists().unwrap());
        assert!(!runner_home.join(".claude.json").try_exists().unwrap());
        // New disposable paths for each launch so a previous auth status cannot affect it.
        for (index, (default, profile)) in
            [(false, false), (false, true), (true, false), (true, true)]
                .into_iter()
                .enumerate()
        {
            let isolated = root.join(format!("platform-{index}"));
            let platform = native(PlatformConfig {
                root_override: Some(isolated.clone()),
                instance_suffix: Some(format!("ade473auth{index}")),
                ..PlatformConfig::default()
            })
            .unwrap();
            let account = if default {
                platform.paths.home().join(".claude")
            } else {
                isolated.join("managed/.claude")
            };
            status(&platform, &exe, &account, default, profile);
        }
    }
}
