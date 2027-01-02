use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    process::{Command, Stdio},
    thread,
    time::Instant,
};

use ade_platform::{
    Environment, HostOs, LaunchSpec, PipedChild, PipedStdio, PlatformConfig, RecordedTree, Signal,
    can_kill_recovery_survivors, host_os, native,
};
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use super::*;
use crate::runtime_packages::{
    InstallPhase,
    strata::{
        ArchiveFormat, ArchivePin, CONTROL_MODULE, CONTROL_VERSION, ENGINE, ENGINE_VERSION,
        Profile, TAR_MARGIN,
    },
};

const PROFILE: &str = "fixture";
const MODEL: &str = "Fixture model";
const OWNER: &str = "0123456789abcdef0123456789abcdef";
const FIXTURE_ARGS: &str = "STRATA_FIXTURE_ARGS";
const FIXTURE_REPLY: &str = "STRATA_FIXTURE_REPLY";
const SERVER: &str = "server";
const BOUND: Duration = Duration::from_secs(30);

/// Stands in for the packaged interpreter: a management request, the owner host, or the server
/// that the host starts.
#[test]
#[ignore = "launched as the supervised Strata Control fixture"]
fn control_fixture() {
    // A batch file receives quoted arguments.
    let args = std::env::var(FIXTURE_ARGS).unwrap().replace('"', "");
    let args: Vec<_> = args.split_ascii_whitespace().collect();
    if args.contains(&SERVER) {
        fixture_server();
    }
    assert!(Path::new("strata_control/management.py").is_file());
    if args.contains(&CONTROL_MODULE) {
        fixture_management();
    }
    assert!(args.contains(&HOST_MODULE));
    fixture_host(&args);
}

fn folder(name: &str) -> PathBuf {
    std::env::var_os(name).unwrap().into()
}

fn fixture_profile(profile: &str) -> (Value, Value, String, String) {
    let saved = fs::read(folder("STRATA_PROFILE_DIR").join(format!("{profile}.json"))).unwrap();
    let revision = hex::encode(Sha256::digest(&saved))[..16].to_owned();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    let source = fs::read(saved["source_config"].as_str().unwrap()).unwrap();
    let digest = hex::encode(Sha256::digest(&source));
    (
        saved,
        serde_json::from_slice(&source).unwrap(),
        revision,
        digest,
    )
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn publish(path: &Path, value: &Value) {
    let next = path.with_extension("next");
    fs::write(&next, value.to_string()).unwrap();
    fs::rename(next, path).unwrap();
}

fn fixture_management() -> ! {
    let mut request = String::new();
    std::io::stdin().read_to_string(&mut request).unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    assert!(std::env::var_os("STRATA_API_KEY").is_none());
    assert_eq!(request["schema_version"], 1);
    let runtime = folder("STRATA_RUNTIME_DIR");
    let instance = read_json(&runtime.join("instance.json"));
    let mut reply = match request["action"].as_str().unwrap() {
        "runtime.start.plan" => {
            let (saved, config, revision, digest) =
                fixture_profile(request["profile"].as_str().unwrap());
            if config["edit_after_plan"] == true {
                fs::write(
                    saved["source_config"].as_str().unwrap(),
                    format!("{config}\n"),
                )
                .unwrap();
            }
            json!({ "ok": true, "plan": {
                "launch": { "profile_revision": revision, "engine_exe": config["exe"] },
                "source_sha256": digest,
            } })
        }
        "runtime.status" => instance.unwrap_or_else(|| json!({ "ok": true, "state": "stopped" })),
        "runtime.stop.plan" => json!({ "ok": true, "plan": {
            "owner_id": OWNER,
            "instance_id": instance.unwrap()["instance_id"],
        } }),
        "runtime.stop" => {
            assert_eq!(request["params"]["if_owner_id"], OWNER);
            assert_eq!(
                request["params"]["if_instance_id"],
                instance.unwrap()["instance_id"]
            );
            fs::write(runtime.join("stop"), b"").unwrap();
            while runtime.join("instance.json").exists() {
                thread::sleep(Duration::from_millis(10));
            }
            json!({ "ok": true, "state": "stopped" })
        }
        action => panic!("unexpected management action {action}"),
    };
    reply["schema_version"] = json!(1);
    fs::write(folder(FIXTURE_REPLY), reply.to_string()).unwrap();
    std::process::exit(0);
}

#[expect(
    clippy::zombie_processes,
    reason = "a crashed host leaves its server behind, which the test then proves is stopped"
)]
fn fixture_host(args: &[&str]) -> ! {
    let value = |flag: &str| {
        let index = args.iter().position(|arg| *arg == flag).unwrap();
        args[index + 1]
    };
    let (saved, config, revision, digest) = fixture_profile(value("--host"));
    assert_eq!(saved["overrides"]["host"], "127.0.0.1");
    assert_eq!(saved["overrides"]["port"], 0);
    let runtime = folder("STRATA_RUNTIME_DIR");
    let instance_path = runtime.join("instance.json");
    let planned = value("--expected-profile-revision") == revision
        && value("--expected-source-sha256") == digest;
    if !planned || config["fails"] == true {
        publish(&instance_path, &json!({ "ok": false, "state": "failed" }));
        thread::sleep(BOUND);
        std::process::exit(6);
    }

    // The server starts only once core has taken its first record of the tree, so that record
    // lacks it and only the record taken at readiness can hold it (local-models.md, Strata
    // serving bridge, "Stop and recovery").
    let record = runtime
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("process.json");
    let deadline = Instant::now() + BOUND;
    while !fs::read(&record).is_ok_and(|bytes| {
        serde_json::from_slice::<Value>(&bytes).is_ok_and(|saved| saved["state"] == "recorded")
    }) {
        assert!(Instant::now() < deadline, "core took no record of the host");
        thread::sleep(Duration::from_millis(10));
    }

    let mut server = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &fixture_name(), "--ignored"])
        .env(FIXTURE_ARGS, SERVER)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    loop {
        if runtime.join("crash").exists() {
            // The server stays behind, as it does when the host is killed.
            std::process::exit(37);
        }
        if runtime.join("stop").exists() {
            server.kill().unwrap();
            server.wait().unwrap();
            fs::remove_file(instance_path).unwrap();
            std::process::exit(0);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn fixture_server() -> ! {
    let runtime = folder("STRATA_RUNTIME_DIR");
    let auth = format!("Bearer {}", std::env::var("STRATA_API_KEY").unwrap());
    let instance = Uuid::now_v7().simple().to_string();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let pid = std::process::id().to_string();
    fs::write(runtime.join("server-pid"), pid).unwrap();
    publish(
        &runtime.join("instance.json"),
        &json!({
            "ok": true,
            "state": "ready",
            "owner_id": OWNER,
            "instance_id": instance,
            "api_url": format!("http://{}", listener.local_addr().unwrap()),
            "api_identity_verified": true,
            "launch_attested": true,
        }),
    );
    loop {
        let (socket, _) = listener.accept().unwrap();
        // The client may leave at any point of a request.
        let _ = fixture_request(socket, &auth, &instance, &runtime);
    }
}

fn fixture_request(
    socket: TcpStream,
    auth: &str,
    instance: &str,
    runtime: &Path,
) -> std::io::Result<()> {
    socket.set_read_timeout(Some(BOUND))?;
    let mut stream = BufReader::new(socket);
    let mut first = String::new();
    stream.read_line(&mut first)?;
    if !first.is_empty() {
        // Each request that reaches the server, so a test can prove that none did.
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(runtime.join("requests"))?
            .write_all(first.as_bytes())?;
    }
    let (mut authenticated, mut length) = (false, 0);
    loop {
        let mut header = String::new();
        if stream.read_line(&mut header)? == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("authorization") {
                authenticated = value.trim() == auth;
            } else if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    let mut socket = stream.into_inner();
    if !authenticated {
        return write!(
            socket,
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
    if first.starts_with("GET /v1/telemetry ") {
        let body = json!({
            "schema_version": 1,
            "instance": { "id": instance, "state": "ready" },
            "model": { "id": MODEL, "loaded": true },
            "devices": [{ "index": 0, "name": "Fixture card", "mem_used": 5, "mem_total": 10 }],
        })
        .to_string();
        return write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
    assert!(first.starts_with("POST /v1/chat/completions "));
    let request: Value = serde_json::from_slice(&body)?;
    assert_eq!(request["model"], MODEL);
    assert_eq!(request["stream"], true);
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: keep-alive\n\n"
    )?;
    write!(socket, "{}", text_event("first "))?;
    socket.flush()?;
    // The rest follows only after the caller has seen the first piece.
    let seen = runtime.join("seen");
    let deadline = Instant::now() + BOUND;
    while !seen.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    write!(socket, "{}", text_event("second"))?;
    if request["messages"][0]["content"] != "cut" {
        write!(socket, "data: [DONE]\n\n")?;
    }
    Ok(())
}

fn text_event(text: &str) -> String {
    let event = json!({ "choices": [{ "index": 0, "delta": { "content": text } }] });
    format!("data: {event}\n\n")
}

fn fixture_name() -> String {
    concat!(module_path!(), "::control_fixture")
        .trim_start_matches("ade_core::")
        .to_owned()
}

/// The fake interpreter. The test harness prints its own lines, so a management reply goes
/// through a file and only that file reaches stdout.
fn interpreter() -> (&'static str, String) {
    let bin = std::env::current_exe().unwrap();
    let bin = bin.to_str().unwrap();
    let test = fixture_name();
    if host_os() == HostOs::Windows {
        let bin = bin.replace('%', "%%");
        let script = format!(
            r#"@echo off
setlocal DisableDelayedExpansion
set "{FIXTURE_ARGS}=%*"
if "%~3"=="{CONTROL_MODULE}" goto management
"{bin}" --exact "{test}" --ignored
exit /b %errorlevel%
:management
set "{FIXTURE_REPLY}=%STRATA_RUNTIME_DIR%\reply"
"{bin}" --exact "{test}" --ignored >nul 2>&1
if errorlevel 1 exit /b 1
type "%{FIXTURE_REPLY}%"
exit /b 0
"#
        );
        ("python.cmd", script.replace('\n', "\r\n"))
    } else {
        let bin = bin.replace('\'', "'\\''");
        let script = format!(
            r#"#!/bin/sh
export {FIXTURE_ARGS}="$*"
if [ "$3" != "{CONTROL_MODULE}" ]; then
  exec '{bin}' --exact '{test}' --ignored
fi
export {FIXTURE_REPLY}="$STRATA_RUNTIME_DIR/reply"
'{bin}' --exact '{test}' --ignored >/dev/null 2>&1 || exit 1
exec /bin/cat "${FIXTURE_REPLY}"
"#
        );
        ("python", script)
    }
}

fn archive(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, bytes, mode) in files {
        let mut header = tar::Header::new_gnu();
        header.set_mode(*mode);
        header.set_size(bytes.len() as u64);
        archive.append_data(&mut header, name, *bytes).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

fn archive_pin(directory: &'static str, bytes: Vec<u8>) -> ArchivePin {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/fixture.tar.gz", listener.local_addr().unwrap());
    let pin = ArchivePin {
        format: ArchiveFormat::TarGz {
            internal_links: false,
        },
        directory,
        url: url.parse().unwrap(),
        sha256: Sha256::digest(&bytes).into(),
        download_bytes: bytes.len() as u64,
        unpacked_limit: TAR_MARGIN,
    };
    thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        let mut stream = BufReader::new(socket);
        let mut line = String::new();
        while stream.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
            line.clear();
        }
        let mut socket = stream.into_inner();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        )
        .unwrap();
        socket.write_all(&bytes).unwrap();
    });
    pin
}

struct Fixture {
    root: tempfile::TempDir,
    serving: StrataServing,
    engine: PathBuf,
    state: PathBuf,
}

impl Fixture {
    /// Stage and select a fake tuple through the same checks as the reviewed one.
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let platform = native(PlatformConfig {
            root_override: Some(root.path().join("data prefix")),
            instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].to_owned()),
            ..Default::default()
        })
        .unwrap();
        let serving = StrataServing::new(&platform);
        let mut config = Profile::current().unwrap().config();
        let (python, script) = interpreter();
        let engine = config.engine.file_name().unwrap().to_str().unwrap();
        let manifest = json!({
            "schema_version": 2,
            "id": "strata-inkling",
            "shape": "inkling2",
            "version": ENGINE_VERSION,
            "platform": config.platform,
            "backend": config.backend,
            "variant": config.variant,
            "entrypoint": engine,
        })
        .to_string();
        let archives = vec![
            archive_pin(
                CONTROL,
                archive(&[
                    ("VERSION", CONTROL_VERSION.as_bytes(), 0o644),
                    ("strata.py", b"", 0o644),
                    ("strata_control/management.py", b"", 0o644),
                    (python, script.as_bytes(), 0o755),
                ]),
            ),
            archive_pin(
                ENGINE,
                archive(&[
                    (engine, b"engine", 0o755),
                    ("engine-component.json", manifest.as_bytes(), 0o644),
                ]),
            ),
        ];
        config.python = Path::new(CONTROL).join(python);
        config.engine_manifest_sha256 = hex::encode(Sha256::digest(&manifest));
        let job = serving
            .packages
            .stage_config(&Handle::current(), config, archives)
            .unwrap();
        let progress = job.wait().await;
        assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
        let staged = serving.packages.inventory().unwrap().staged.unwrap();
        serving.packages.select_staged(&staged).unwrap();
        let entry = serving.packages.management_entrypoint(&staged).unwrap();
        let (engine, state) = (entry.engine.clone(), entry.state.clone());
        drop(entry);
        Self {
            root,
            serving,
            engine,
            state,
        }
    }

    fn settings(&self, name: &str, extra: &Value) -> ServingSettings {
        let run_config = self.root.path().join(name);
        let mut config = json!({ "exe": self.engine, "args": [] });
        for (key, value) in extra.as_object().unwrap() {
            config[key] = value.clone();
        }
        fs::write(&run_config, config.to_string()).unwrap();
        ServingSettings {
            profile: PROFILE.into(),
            run_config,
            parallel: Some(2),
            max_queue: None,
            queue_timeout_seconds: None,
        }
    }

    /// The private folder of the running launch. A ready launch leaves no older one.
    fn runtime(&self) -> PathBuf {
        let mut found = fs::read_dir(&self.state)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let name = path.file_name().unwrap().to_str().unwrap();
                name.starts_with(RUNTIME_PREFIX)
            });
        let runtime = found.next().unwrap();
        assert!(found.next().is_none());
        runtime
    }

    fn saved_profile(&self) -> Value {
        read_json(&self.state.join("profiles").join(format!("{PROFILE}.json"))).unwrap()
    }

    fn address(&self) -> SocketAddr {
        let origin = &self.serving.launch.as_ref().unwrap().service.origin;
        origin.strip_prefix("http://").unwrap().parse().unwrap()
    }
}

/// What a core that ended without a stop leaves in the slot: the record of a tree whose server
/// still runs.
fn leave_a_recorded_server(fixture: &Fixture) -> (PipedChild, SocketAddr) {
    let lost = fixture.root.path().join("lost host");
    fs::create_dir(&lost).unwrap();
    let mut env = Environment::new();
    for (name, value) in std::env::vars_os() {
        env.set(name, value);
    }
    env.set(FIXTURE_ARGS, SERVER);
    env.set("STRATA_RUNTIME_DIR", lost.as_os_str());
    env.set("STRATA_API_KEY", "lost");
    let name = fixture_name();
    let server = fixture
        .serving
        .processes
        .spawn_piped(
            &LaunchSpec {
                program: std::env::current_exe().unwrap(),
                args: ["--exact", name.as_str(), "--ignored"]
                    .map(OsString::from)
                    .into(),
                cwd: lost.clone(),
                env,
                tag: format!("{RUNTIME_PREFIX}{}", Uuid::now_v7()),
                sandbox: None,
            },
            PipedStdio {
                stdin: false,
                stdout: false,
                stderr: false,
            },
        )
        .unwrap();
    let instance = lost.join("instance.json");
    wait_until(|| read_json(&instance).is_some());
    let published = read_json(&instance).unwrap();
    let origin = published["api_url"].as_str().unwrap();
    let tree = server.tree.record().unwrap();
    fixture
        .serving
        .packages
        .store
        .lock_package_slot(RUNTIME)
        .unwrap()
        .save(
            "process.json",
            &json!({ "state": "recorded", "tree": tree }),
        )
        .unwrap();
    let address = origin.strip_prefix("http://").unwrap().parse().unwrap();
    (server, address)
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + BOUND;
    while !done() {
        assert!(Instant::now() < deadline, "fixture deadline");
        thread::sleep(Duration::from_millis(20));
    }
}

fn refuses(address: SocketAddr) -> bool {
    TcpStream::connect_timeout(&address, Duration::from_secs(3)).is_err()
}

/// How many requests the fixture server of this launch folder has read.
fn requests(runtime: &Path) -> usize {
    fs::read_to_string(runtime.join("requests"))
        .unwrap_or_default()
        .lines()
        .count()
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            found.extend(files(&entry.path()));
        } else {
            found.push(entry.path());
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn a_planned_profile_serves_streams_and_stops_its_whole_tree() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    assert!(matches!(
        fixture.serving.process(),
        ProcessState::Running { .. }
    ));

    let telemetry = fixture.serving.telemetry().await.unwrap();
    let expected = Profile::current().unwrap();
    assert_eq!(telemetry.backend.platform, expected.platform);
    assert_eq!(telemetry.backend.backend, expected.backend);
    assert_eq!(telemetry.backend.gpu, GpuStatus::VerificationPending);
    assert_eq!(telemetry.model, MODEL);
    assert_eq!(telemetry.readiness, ModelReadiness::Ready);
    assert_eq!(telemetry.devices[0].total_bytes, Some(10.0));

    let seen = fixture.runtime().join("seen");
    let mut pieces = Vec::new();
    fixture
        .serving
        .answer("hello", 16, |text| {
            pieces.push(text.to_owned());
            fs::write(&seen, b"").unwrap();
        })
        .await
        .unwrap();
    assert_eq!(pieces, ["first ", "second"]);
    let cut = fixture.serving.answer("cut", 16, |_| {}).await;
    assert_eq!(cut, Err(ServingError::Interrupted));

    let address = fixture.address();
    assert!(!refuses(address));
    fixture.serving.stop().unwrap();
    assert_eq!(fixture.serving.process(), ProcessState::Stopped);
    assert!(refuses(address));
    assert_eq!(
        fixture.serving.telemetry().await,
        Err(ServingError::NotServing)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_key_stays_out_of_the_saved_files() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    assert_eq!(
        fixture.saved_profile()["overrides"],
        json!({ "host": "127.0.0.1", "port": 0, "offline": true, "parallel": 2 })
    );
    let key = fixture.serving.launch.as_ref().unwrap().service.key.clone();
    assert_eq!(key.len(), 64);
    for path in files(&fixture.state) {
        // A lock held by the running core cannot be read on Windows.
        let Ok(bytes) = fs::read(&path) else { continue };
        assert!(
            !bytes
                .windows(key.len())
                .any(|window| window == key.as_bytes()),
            "{}",
            path.display()
        );
    }
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_after_a_crash_ends_the_orphaned_server_first() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let (orphan, lost) = (fixture.address(), fixture.runtime());
    fs::write(lost.join("crash"), b"").unwrap();
    wait_until(|| matches!(fixture.serving.process(), ProcessState::Crashed { .. }));

    fixture.serving.start(&settings).await.unwrap();
    assert!(refuses(orphan));
    assert!(!refuses(fixture.address()));
    assert_ne!(fixture.runtime(), lost);
    assert!(!lost.exists());
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_host_crash_telemetry_and_answers_fail_before_any_request() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let (orphan, lost) = (fixture.address(), fixture.runtime());
    fs::write(lost.join("crash"), b"").unwrap();
    wait_until(|| matches!(fixture.serving.process(), ProcessState::Crashed { .. }));
    let before = requests(&lost);

    assert_eq!(
        fixture.serving.telemetry().await,
        Err(ServingError::NotServing)
    );
    let mut pieces = Vec::new();
    let answer = fixture
        .serving
        .answer("hello", 16, |text| pieces.push(text.to_owned()))
        .await;
    assert_eq!(answer, Err(ServingError::NotServing));
    assert!(pieces.is_empty());
    assert_eq!(requests(&lost), before);
    // The server is still there, so the refusal came from core.
    assert!(!refuses(orphan));

    fixture.serving.stop().unwrap();
    fixture.serving.start(&settings).await.unwrap();
    assert_eq!(fixture.serving.telemetry().await.unwrap().model, MODEL);
    let seen = fixture.runtime().join("seen");
    fixture
        .serving
        .answer("hello", 16, |text| {
            pieces.push(text.to_owned());
            fs::write(&seen, b"").unwrap();
        })
        .await
        .unwrap();
    assert_eq!(pieces, ["first ", "second"]);
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_after_a_core_restart_without_proof_keeps_the_saved_profile() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    let refused: Result<(), ServingError> = Err(Failure::RecoveryRequired.into());

    let saved = fixture.saved_profile();
    let (server, address) = leave_a_recorded_server(&fixture);
    let mut changed = settings.clone();
    changed.parallel = Some(4);
    let result = fixture.serving.start(&changed).await;
    if can_kill_recovery_survivors() {
        // The exact survivor ends by its identity, and the containment decides the proof.
        assert!(server.tree.wait(BOUND).unwrap().is_some());
        assert!(refuses(address));
        if result.is_ok() {
            assert_eq!(fixture.saved_profile()["overrides"]["parallel"], 4);
            fixture.serving.stop().unwrap();
        } else {
            assert_eq!(result, refused);
            assert_eq!(fixture.saved_profile(), saved);
        }
    } else {
        // No kill by PID: the survivor refuses the start and keeps running.
        assert_eq!(result, refused);
        assert_eq!(fixture.saved_profile(), saved);
        assert_eq!(fixture.serving.process(), ProcessState::Stopped);
        assert_eq!(server.tree.try_wait().unwrap(), None);
        assert!(!refuses(address));
        server.tree.stop(Signal::Kill, BOUND).unwrap();
    }

    // A core that ended between its start marker and the record leaves no proof on any system.
    let saved = fixture.saved_profile();
    let boot = fixture.serving.processes.boot_id();
    fixture
        .serving
        .packages
        .store
        .lock_package_slot(RUNTIME)
        .unwrap()
        .save(
            "process.json",
            &json!({ "state": "starting", "boot": boot.as_str() }),
        )
        .unwrap();
    let mut other = settings;
    other.parallel = Some(8);
    assert_eq!(fixture.serving.start(&other).await, refused);
    assert_eq!(fixture.saved_profile(), saved);
    assert_eq!(fixture.serving.process(), ProcessState::Stopped);
    fixture.serving.supervisor.reset_recovery(|| true).unwrap();
    fixture.serving.start(&other).await.unwrap();
    assert_eq!(fixture.saved_profile()["overrides"]["parallel"], 8);
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_core_restart_ends_the_host_and_the_server_it_started() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let (address, lost) = (fixture.address(), fixture.runtime());
    let server: u32 = fs::read_to_string(lost.join("server-pid"))
        .unwrap()
        .parse()
        .unwrap();
    let record = fixture
        .serving
        .packages
        .store
        .directory(RUNTIME)
        .unwrap()
        .join("process.json");
    let record = read_json(&record).unwrap();
    assert_eq!(record["state"], "recorded");
    let tree: RecordedTree = serde_json::from_value(record["tree"].clone()).unwrap();
    // The fixture host starts its server after the first record, so only the record taken at
    // readiness has it.
    assert!(tree.members.iter().any(|member| member.pid == server));

    // The core ends without a stop and a new one starts on the same data.
    fixture.serving.supervisor.end_without_stop();
    let restarted = native(PlatformConfig {
        root_override: Some(fixture.root.path().join("data prefix")),
        instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].to_owned()),
        ..Default::default()
    })
    .unwrap();
    let lost_core = std::mem::replace(&mut fixture.serving, StrataServing::new(&restarted));
    let saved = fixture.saved_profile();
    let mut changed = settings;
    changed.parallel = Some(4);
    let result = fixture.serving.start(&changed).await;
    let refused: Result<(), ServingError> = Err(Failure::RecoveryRequired.into());
    if can_kill_recovery_survivors() {
        // Both ended by their recorded identities, and the containment decides the proof.
        assert!(refuses(address));
        let left = restarted
            .processes
            .find_survivors(&[tree])
            .unwrap()
            .pop()
            .unwrap();
        assert!(left.exact.is_empty() && left.related.is_empty(), "{left:?}");
        if result.is_ok() {
            assert_eq!(fixture.saved_profile()["overrides"]["parallel"], 4);
            assert!(!lost.exists());
            fixture.serving.stop().unwrap();
        } else {
            assert_eq!(result, refused);
            assert_eq!(fixture.saved_profile(), saved);
        }
    } else {
        // No kill by PID: the host and its server keep running and the start is refused.
        assert_eq!(result, refused);
        assert_eq!(fixture.saved_profile(), saved);
        assert!(!refuses(address));
        fs::write(lost.join("stop"), b"").unwrap();
        wait_until(|| refuses(address));
    }
    drop(lost_core);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_config_changed_after_the_plan_does_not_launch() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({ "edit_after_plan": true }));
    assert_eq!(
        fixture.serving.start(&settings).await,
        Err(Failure::Readiness.into())
    );
    assert!(fixture.serving.launch.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_engine_outside_the_tuple_is_refused_before_the_host_starts() {
    let mut fixture = Fixture::new().await;
    let other = fixture.root.path().join("other-engine");
    let settings = fixture.settings("run.json", &json!({ "exe": other }));
    assert_eq!(
        fixture.serving.start(&settings).await,
        Err(ServingError::EngineMismatch)
    );
    assert_eq!(fixture.serving.process(), ProcessState::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_that_fail_to_start_bring_the_previous_ones_back() {
    let mut fixture = Fixture::new().await;
    let settings = fixture.settings("run.json", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let mut rejected = fixture.settings("rejected.json", &json!({ "fails": true }));
    rejected.parallel = Some(4);
    assert_eq!(
        fixture.serving.apply(&rejected).await,
        Err(Failure::Readiness.into())
    );
    assert!(matches!(
        fixture.serving.process(),
        ProcessState::Running { .. }
    ));
    assert_eq!(fixture.serving.launch.as_ref().unwrap().settings, settings);
    assert_eq!(fixture.saved_profile()["overrides"]["parallel"], 2);
    fixture.serving.stop().unwrap();
}

#[test]
fn an_answer_is_read_across_any_chunk_boundary_and_needs_its_final_event() {
    let text = "h\u{e9}llo";
    let stream = format!(
        ": keep-alive\n\n{}data: [DONE]\n\n",
        text_event(text).replace('\n', "\r\n")
    );
    for size in 1..stream.len() {
        let mut events = AnswerEvents::default();
        let mut answer = String::new();
        let finished: Vec<_> = stream
            .as_bytes()
            .chunks(size)
            .map(|chunk| events.read(chunk, &mut |piece: &str| answer.push_str(piece)))
            .collect();
        assert_eq!(finished.last(), Some(&Ok(true)));
        assert!(
            finished[..finished.len() - 1]
                .iter()
                .all(|done| *done == Ok(false))
        );
        assert_eq!(answer, text);
    }
    let failed = AnswerEvents::default().read(
        b"data: {\"error\":{\"message\":\"stopped\"}}\n\n",
        &mut |_: &str| {},
    );
    assert_eq!(failed, Err(ServingError::Interrupted));
}

#[test]
fn every_gpu_profile_waits_for_live_evidence() {
    let platforms: BTreeSet<_> = GPU_PROFILES
        .iter()
        .map(|profile| (profile.platform, profile.backend, profile.packaged))
        .collect();
    assert_eq!(
        platforms,
        BTreeSet::from([
            ("linux-x86_64", "hip", true),
            ("macos-arm64", "metal", true),
            ("windows-x86_64", "cuda13", false),
            ("windows-x86_64", "hip", true),
        ])
    );
    assert!(
        GPU_PROFILES
            .iter()
            .all(|profile| profile.status == GpuStatus::VerificationPending)
    );
}

#[test]
fn an_answer_cut_by_the_token_limit_is_never_complete() {
    let event = json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "length" }] });
    let stream = format!("{}data: {event}\n\ndata: [DONE]\n\n", text_event("partial"));
    let mut answer = String::new();
    let cut = AnswerEvents::default().read(stream.as_bytes(), &mut |piece: &str| {
        answer.push_str(piece);
    });
    assert_eq!(cut, Err(ServingError::Interrupted));
    assert_eq!(answer, "partial");

    let event = json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }] });
    let stream = format!("{}data: {event}\n\ndata: [DONE]\n\n", text_event("whole"));
    let done = AnswerEvents::default().read(stream.as_bytes(), &mut |_: &str| {});
    assert_eq!(done, Ok(true));
}

#[test]
fn a_failed_management_request_reaches_the_shared_error_without_its_reason() {
    assert_eq!(
        ServingError::from(BridgeError::Timeout),
        Failure::Readiness.into()
    );
    for error in [
        BridgeError::Process,
        BridgeError::Protocol,
        BridgeError::Refused {
            reason: Some("profile_locked".into()),
        },
    ] {
        assert_eq!(ServingError::from(error), Failure::Process.into());
    }
}
