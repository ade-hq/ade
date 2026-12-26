#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    windows::run();
}

#[cfg(windows)]
mod windows {

    use std::ffi::OsStr;
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use ade_platform::{
        Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, PlatformConfig, PlatformError,
        Signal, UnitState, native,
    };
    use chrono::{SecondsFormat, TimeDelta, Utc};
    use serde_json::{Value, json};

    const VERSION: &str = "2.1.358";
    const RESPONSE: &str = "ade-usage";
    const ASK: &[u8] = b"{\"type\":\"control_request\",\"request_id\":\"ade-usage\",\"request\":{\"subtype\":\"get_usage\",\"skip_behaviors\":true}}\n";
    const WAIT: Duration = Duration::from_secs(20);

    #[derive(Clone, Default)]
    struct Requests {
        hello: usize,
        profile: usize,
        usage: usize,
        inference: usize,
        other: usize,
    }

    struct Server {
        port: u16,
        requests: Arc<Mutex<Requests>>,
    }

    impl Server {
        fn start() -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(Mutex::new(Requests::default()));
            let counts = requests.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    respond(stream, &counts).ok();
                }
            });
            Self { port, requests }
        }

        fn take_requests(&self) -> Requests {
            std::mem::take(&mut *self.requests.lock().unwrap())
        }
    }

    fn respond(mut stream: TcpStream, counts: &Mutex<Requests>) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut request = String::new();
        let mut reader = BufReader::new((&mut stream).take(8192));
        reader.read_line(&mut request)?;
        let mut header = String::new();
        loop {
            header.clear();
            if reader.read_line(&mut header)? == 0 || header == "\r\n" {
                break;
            }
        }
        let mut words = request.split_whitespace();
        let method = words.next().unwrap_or("");
        let path = words.next().unwrap_or("").split('?').next().unwrap_or("");
        let (status, body) = {
            let mut counts = counts.lock().unwrap();
            match (method, path) {
                (_, "/api/hello") => {
                    counts.hello += 1;
                    ("200 OK", json!({}))
                }
                ("GET", "/api/oauth/profile") => {
                    counts.profile += 1;
                    (
                        "200 OK",
                        json!({
                            "account": {
                                "uuid": "00000000-0000-4000-8000-000000000001",
                                "email": "probe@example.invalid", "has_claude_max": true,
                                "display_name": "Stand-in", "full_name": "Stand-in", "has_claude_pro": false
                            },
                            "organization": {
                                "uuid": "00000000-0000-4000-8000-000000000002",
                                "organization_type": "claude_max", "subscription_status": "active",
                                "name": "Stand-in", "billing_type": "stripe_subscription",
                                "rate_limit_tier": "default_claude_max_5x", "has_extra_usage_enabled": false
                            }
                        }),
                    )
                }
                ("GET", "/api/oauth/usage") => {
                    counts.usage += 1;
                    let reset = (Utc::now() + TimeDelta::hours(3))
                        .to_rfc3339_opts(SecondsFormat::Secs, true);
                    let window = json!({"utilization": 27, "resets_at": reset});
                    (
                        "200 OK",
                        json!({"five_hour": window, "seven_day": window, "limits": [{
                            "kind": "session", "group": "session", "percent": 27,
                            "resets_at": reset, "severity": "normal", "is_active": true
                        }]}),
                    )
                }
                (_, path) if path.starts_with("/v1/messages") => {
                    counts.inference += 1;
                    ("403 Forbidden", json!({}))
                }
                _ => {
                    counts.other += 1;
                    ("404 Not Found", json!({}))
                }
            }
        };
        let body = body.to_string();
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        if method != "HEAD" {
            stream.write_all(body.as_bytes())?;
        }
        stream.flush()
    }

    struct Probe<'a> {
        platform: &'a Platform,
        root: PathBuf,
        exe: PathBuf,
        server: Server,
    }

    struct CaseResult {
        fresh: bool,
        native_started: bool,
        usage_requested: bool,
    }

    struct Observation {
        outcome: &'static str,
        stdin_closed: bool,
        root_gone: bool,
        job_empty: bool,
        forced: bool,
    }

    impl Probe<'_> {
        fn run_case(
            &self,
            label: &str,
            use_cmd: bool,
            file: bool,
            with_root: bool,
            extra: Option<&str>,
        ) -> CaseResult {
            let dir = self.root.join(label);
            let home = dir.join("home");
            let account = home.join(".claude");
            let cwd = dir.join("work");
            let temp = dir.join("temp");
            for path in [&account, &cwd, &temp] {
                fs::create_dir_all(path).unwrap();
            }
            synthetic_subscription(&account);

            let profile = self.platform.shells.base_environment(false).unwrap().env;
            let mut env = Environment::new();
            if let Some(path) = profile.get(OsStr::new("PATH")) {
                env.set("PATH", path);
            }
            env.set("HOME", home.as_os_str());
            env.set("CLAUDE_CONFIG_DIR", account.as_os_str());
            env.set("TMP", temp.as_os_str());
            env.set("TEMP", temp.as_os_str());
            env.set("CI", "1");
            env.set("LANG", "C.UTF-8");
            env.set(
                "ANTHROPIC_BASE_URL",
                format!("http://127.0.0.1:{}", self.server.port),
            );
            for name in [
                "DISABLE_AUTOUPDATER",
                "DISABLE_TELEMETRY",
                "DISABLE_ERROR_REPORTING",
                "CLAUDE_CODE_DISABLE_TERMINAL_TITLE",
            ] {
                env.set(name, "1");
            }
            env.set("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
            if with_root {
                env.set(
                    "SystemRoot",
                    profile
                        .get(OsStr::new("SystemRoot"))
                        .expect("profile SystemRoot"),
                );
            }
            if let Some(name) = extra {
                let folder = home.join(name);
                fs::create_dir_all(&folder).unwrap();
                env.set(name, folder.as_os_str());
            }
            let program = if use_cmd {
                let shim = dir.join("claude.cmd");
                // The probe selects a standalone shim without an adjacent npm package.
                fs::write(
                    &shim,
                    format!("@echo off\r\n\"{}\" %*\r\n", self.exe.display()),
                )
                .unwrap();
                shim
            } else {
                self.exe.clone()
            };
            let mut spec = LaunchSpec {
                program,
                args: vec!["--version".into()],
                cwd: cwd.clone(),
                env,
                tag: format!("ade-473:{label}"),
                sandbox: None,
            };
            let version = self.observe(&spec, false);
            println!("ADE-473 {label} version={}", version.outcome);
            let settings = if file {
                let path = dir.join("settings.json");
                fs::write(&path, r#"{"disableAllHooks":true}"#).unwrap();
                path.into_os_string()
            } else {
                r#"{"disableAllHooks":true}"#.into()
            };
            spec.args = [
                "--safe-mode".into(),
                "--setting-sources".into(),
                "".into(),
                "--settings".into(),
                settings,
                "--strict-mcp-config".into(),
                "--tools".into(),
                "".into(),
                "--print".into(),
                "--output-format".into(),
                "stream-json".into(),
                "--verbose".into(),
                "--no-session-persistence".into(),
                "--input-format".into(),
                "stream-json".into(),
            ]
            .into();
            self.server.take_requests();
            let usage = self.observe(&spec, true);
            let hits = self.server.take_requests();
            let folder_free = fs::rename(&cwd, dir.join("work-finished")).is_ok();
            println!(
                "ADE-473 {label} get_usage={} hello={} profile={} usage={} inference={} other={}",
                usage.outcome, hits.hello, hits.profile, hits.usage, hits.inference, hits.other
            );
            println!("ADE-473 {label} stdin_closed={}", usage.stdin_closed);
            println!(
                "ADE-473 {label} root_gone={} forced={}",
                usage.root_gone, usage.forced
            );
            println!("ADE-473 {label} job_empty={}", usage.job_empty);
            println!("ADE-473 {label} folder_free={folder_free}");
            assert_eq!(hits.inference, 0, "model request reached the stand-in");
            assert_ne!(usage.outcome, "unexpected_model_turn");
            CaseResult {
                fresh: hits.usage > 0
                    && usage.outcome == "fresh_windows"
                    && usage.stdin_closed
                    && usage.root_gone
                    && usage.job_empty
                    && !usage.forced
                    && folder_free,
                native_started: version.outcome == "pinned_version" && usage.stdin_closed,
                usage_requested: hits.usage > 0,
            }
        }

        fn observe(&self, spec: &LaunchSpec, ask: bool) -> Observation {
            let child = self.platform.processes.spawn_piped(
                spec,
                PipedStdio {
                    stdin: ask,
                    stdout: true,
                    stderr: false,
                },
            );
            let mut child = match child {
                Ok(child) => child,
                Err(error) => {
                    let rejected = matches!(&error, PlatformError::InvalidInput { .. });
                    return Observation {
                        outcome: if rejected {
                            "invalid_launch_argument"
                        } else {
                            "spawn_failed"
                        },
                        stdin_closed: false,
                        root_gone: false,
                        job_empty: false,
                        forced: false,
                    };
                }
            };
            let (send, receive) = mpsc::channel();
            let output = child.stdout.take().unwrap();
            std::thread::spawn(move || {
                for line in BufReader::new(output).lines().take(4096) {
                    if send.send(line.unwrap_or_default()).is_err() {
                        break;
                    }
                }
            });
            let deadline = Instant::now() + WAIT;
            let mut outcome = "no_output";
            let mut processed = false;
            if let Some(input) = child.stdin.as_mut() {
                outcome = if input.write_all(ASK).and_then(|_| input.flush()).is_ok() {
                    "no_control_response"
                } else {
                    "stdin_failed"
                };
            }
            while let Ok(line) =
                receive.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if ask {
                    if let Ok(value) = serde_json::from_str::<Value>(&line) {
                        if value["type"] == "assistant" {
                            outcome = "unexpected_model_turn";
                            break;
                        }
                        let reply = &value["response"];
                        if value["type"] == "control_response" && reply["request_id"] == RESPONSE {
                            let report = &reply["response"];
                            outcome = if reply["subtype"] != "success" {
                                "control_error"
                            } else if report["subscription_type"].is_null() {
                                "no_subscription"
                            } else if report["rate_limits_available"] != true
                                || report["rate_limits"].is_null()
                            {
                                "no_windows"
                            } else {
                                "control_windows"
                            };
                            processed = true;
                            break;
                        }
                    }
                } else if line.trim() == format!("{VERSION} (Claude Code)") {
                    outcome = "pinned_version";
                    break;
                }
            }
            if outcome == "control_windows" {
                let save_deadline = Instant::now() + Duration::from_secs(2);
                while !fresh_usage_file(spec) && Instant::now() < save_deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            let stdin_closed = child.stdin.take().is_some();
            let root = child.tree.wait(Duration::from_secs(4)).ok().flatten();
            let forced = root.is_none() || !matches!(child.tree.unit(), Ok(UnitState::Empty));
            if forced {
                let _ = child.tree.stop(Signal::Terminate, Duration::from_secs(1));
            }
            let root_gone = child.tree.try_wait().is_ok_and(|status| status.is_some());
            let job_empty = matches!(child.tree.unit(), Ok(UnitState::Empty));
            if processed
                && outcome == "control_windows"
                && root == Some(ExitStatus::WindowsCode { code: 0 })
                && fresh_usage_file(spec)
            {
                outcome = "fresh_windows";
            }
            Observation {
                outcome,
                stdin_closed,
                root_gone,
                job_empty,
                forced,
            }
        }
    }

    fn synthetic_subscription(account: &Path) {
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
            + 3_600_000;
        fs::write(
        account.join(".credentials.json"),
        json!({
            "organizationUuid": "00000000-0000-4000-8000-000000000002",
            "claudeAiOauth": {
                "accessToken": "local-only-ade-473", "refreshToken": "local-only-ade-473-refresh",
                "expiresAt": expires as u64,
                "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
                "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"
            }
        })
        .to_string(),
    )
    .unwrap();
        fs::write(
            account.join(".claude.json"),
            json!({
                "hasCompletedOnboarding": true,
                "theme": "dark",
                "oauthAccount": {
                    "accountUuid": "00000000-0000-4000-8000-000000000001",
                    "organizationUuid": "00000000-0000-4000-8000-000000000002",
                    "emailAddress": "probe@example.invalid",
                    "organizationType": "claude_max", "billingType": "stripe_subscription"
                }
            })
            .to_string(),
        )
        .unwrap();
    }

    fn fresh_usage_file(spec: &LaunchSpec) -> bool {
        let account = Path::new(spec.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        fs::read(account.join(".claude.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|state| state["cachedUsageUtilization"]["fetchedAtMs"].as_u64())
            .is_some_and(|time| (now.saturating_sub(60_000)..=now).contains(&time))
    }

    pub fn run() {
        let mut arguments = std::env::args().skip(1);
        if arguments.next().as_deref() == Some("--connect-probe") {
            let destination: SocketAddr = arguments.next().unwrap().parse().unwrap();
            let connected =
                TcpStream::connect_timeout(&destination, Duration::from_secs(3)).is_ok();
            std::process::exit(if connected { 0 } else { 4 });
        }
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(std::env::var("ADE_473_NETWORK_PROVED").as_deref(), Ok("1"));
        let root = PathBuf::from(std::env::var_os("ADE_473_ROOT").unwrap());
        let exe = root.join("program/claude.exe");
        let runner = PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap())
            .canonicalize()
            .unwrap();
        assert!(root.canonicalize().unwrap().starts_with(runner) && exe.is_file());

        let platform = native(PlatformConfig {
            root_override: Some(root.join("platform")),
            instance_suffix: Some("ade473".to_owned()),
            ..PlatformConfig::default()
        })
        .unwrap();
        let probe = Probe {
            platform: &platform,
            root,
            exe,
            server: Server::start(),
        };
        probe.run_case("exe-short", false, false, false, None);
        let with_root = probe.run_case("exe-systemroot", false, false, true, None);
        if !with_root.fresh && (!with_root.native_started || with_root.usage_requested) {
            for variable in ["USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
                probe.run_case(variable, false, false, true, Some(variable));
            }
        }
        probe.run_case("cmd-inline", true, false, true, None);
        let cmd_file = probe.run_case("cmd-file", true, true, true, None);
        println!(
            "ADE-473 result native_usage_route={} cmd_usage_route={} native_fresh={} cmd_fresh={}",
            with_root.usage_requested, cmd_file.usage_requested, with_root.fresh, cmd_file.fresh
        );
        assert!(
            with_root.fresh && cmd_file.fresh,
            "see the recorded probe results"
        );
    }
}
