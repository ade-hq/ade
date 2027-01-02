use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Instant,
};

use ade_platform::{
    CardDriver, GpuMemory, PlatformConfig, RecordedTree, can_kill_recovery_survivors,
    fixture_fs::bind_unix_socket, native,
};
use flate2::{Compression, write::GzEncoder};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;

use super::*;
use crate::runtime_packages::{
    InstallPhase, PackagePin,
    vllm::{output::AnswerEnd, placement::TensorParallel},
};

const MODEL: &str = "fixture-model";
const FIRST: &str = "1.0.0";
const SECOND: &str = "2.0.0";
/// A build whose server exits before it is ready.
const BROKEN: &str = "9.9.9";
const FIXTURE_ARGS: &str = "VLLM_FIXTURE_ARGS";
const FIXTURE_VERSION: &str = "VLLM_FIXTURE_VERSION";
const WORKER: &str = "worker";
/// The model folder's file that tells the fixture server how to answer.
const BEHAVIOUR: &str = "fixture.json";
/// The data folder of the fixtures. Its space checks that core copes with one in its paths.
const DATA: &str = "data prefix";
/// The data folder of the case with the real vLLM.
const REAL_DATA: &str = "data";
const BOUND: Duration = Duration::from_secs(30);

/// Stands in for `bin/ade-vllm`, and for the worker process it starts, as vLLM starts its engine
/// core: the worker is the one that listens.
#[test]
#[ignore = "launched as the supervised vLLM fixture"]
fn vllm_fixture() {
    // A batch file receives quoted arguments.
    let args = std::env::var(FIXTURE_ARGS).unwrap().replace('"', "");
    let args: Vec<_> = args.split_ascii_whitespace().collect();
    if args.first() == Some(&WORKER) {
        fixture_worker(&args);
    }
    fixture_launcher(&args);
}

fn folder(name: &str) -> PathBuf {
    std::env::var_os(name).unwrap().into()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

#[expect(
    clippy::zombie_processes,
    reason = "a crashed launcher leaves its worker behind on purpose, as a killed vLLM server does"
)]
fn fixture_launcher(args: &[&str]) -> ! {
    let value = |flag: &str| {
        let index = args.iter().position(|arg| *arg == flag).unwrap();
        args[index + 1]
    };
    assert_eq!(args[0], "serve");
    let home = folder("HOME");
    assert!(home.is_dir());
    let key = std::env::var("VLLM_API_KEY").unwrap();
    assert_eq!(key.len(), 64);
    assert!(!args.iter().any(|arg| arg.contains(&key)));
    let behaviour = read_json(&Path::new(args[1]).join(BEHAVIOUR)).unwrap_or_default();
    if let Some(cards) = behaviour["cards"].as_str() {
        assert!(std::env::var_os("VLLM_TARGET_DEVICE").is_none());
        assert_eq!(std::env::var("HIP_VISIBLE_DEVICES").unwrap(), cards);
    } else {
        // The CPU path of 20-A.
        assert_eq!(std::env::var("VLLM_TARGET_DEVICE").unwrap(), "cpu");
        assert_eq!(std::env::var("HIP_VISIBLE_DEVICES").unwrap(), "");
    }
    for (name, expected) in [
        ("VLLM_CACHE_ROOT", home.join("cache")),
        ("VLLM_CONFIG_ROOT", home.join("config")),
    ] {
        assert_eq!(folder(name), expected);
    }
    // vLLM binds `ipc://$VLLM_RPC_BASE_PATH/<uuid4>` before it serves (local-engines.md 5.1).
    let sockets = folder("VLLM_RPC_BASE_PATH");
    if host_os() != HostOs::Windows {
        let socket = sockets.join(Uuid::now_v7().hyphenated().to_string());
        bind_unix_socket(&socket).expect("a socket in VLLM_RPC_BASE_PATH");
        fs::write(home.join("socket"), socket.as_os_str().as_encoded_bytes()).unwrap();
    }
    assert_eq!(folder("TMPDIR"), sockets);
    fs::write(home.join("args"), args.join(" ")).unwrap();
    if std::env::var(FIXTURE_VERSION).unwrap() == BROKEN {
        std::process::exit(6);
    }

    // The worker starts only once core has taken its first record of the tree, so only the
    // record taken at readiness can hold it (local-engines.md 5).
    let record = home
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("process.json");
    let deadline = Instant::now() + BOUND;
    while !read_json(&record).is_some_and(|saved| saved["state"] == "recorded") {
        assert!(
            Instant::now() < deadline,
            "core took no record of the server"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let worker = format!(
        "{WORKER} {} {} {}",
        value("--port"),
        value("--served-model-name"),
        args[1]
    );
    let mut worker = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &fixture_name(), "--ignored"])
        .env(FIXTURE_ARGS, worker)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    loop {
        if home.join("crash").exists() {
            // The worker stays behind, as it does when the server is killed.
            std::process::exit(37);
        }
        if home.join("stop").exists() {
            worker.kill().unwrap();
            worker.wait().unwrap();
            std::process::exit(0);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn fixture_worker(args: &[&str]) -> ! {
    let [_, port, served, model] = args else {
        panic!("worker arguments");
    };
    let home = folder("HOME");
    let auth = format!("Bearer {}", std::env::var("VLLM_API_KEY").unwrap());
    let listener =
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port.parse().unwrap())).unwrap();
    fs::write(home.join("worker-pid"), std::process::id().to_string()).unwrap();
    loop {
        let (socket, _) = listener.accept().unwrap();
        let behaviour = read_json(&Path::new(model).join(BEHAVIOUR)).unwrap_or_default();
        // The client may leave at any point of a request.
        let _ = fixture_request(socket, &auth, served, &behaviour, &home);
    }
}

fn fixture_request(
    socket: TcpStream,
    auth: &str,
    served: &str,
    behaviour: &Value,
    home: &Path,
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
            .open(home.join("requests"))?
            .write_all(first.as_bytes())?;
    }
    let (mut authenticated, mut length) = (false, 0);
    loop {
        let mut header = String::new();
        if stream.read_line(&mut header)? == 0 || header == "\r\n" {
            break;
        }
        let header = header.trim_end();
        if let Some((name, value)) = header.split_once(':') {
            let value = value.trim();
            if name.eq_ignore_ascii_case("authorization") {
                authenticated = value == auth;
            } else if name.eq_ignore_ascii_case("content-length") {
                length = value.parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    // One request on each connection: a client must not keep it for the next request.
    let mut socket = stream.into_inner();
    if !authenticated {
        return socket.write_all(
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    if first.starts_with("GET /v1/models ") {
        let listed = if behaviour["other_model"] == true {
            "other-model"
        } else {
            served
        };
        let mut model = json!({ "id": listed });
        if let Some(length) = behaviour.get("max_model_len") {
            model["max_model_len"] = length.clone();
        }
        let reply = json!({ "object": "list", "data": [model] }).to_string();
        return write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
    }
    assert!(first.starts_with("POST /v1/chat/completions "));
    let request: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["model"], served);
    assert_eq!(request["stream"], true);
    socket.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    )?;
    for text in ["first ", "second"] {
        let event = json!({ "choices": [{ "index": 0, "delta": { "content": text } }] });
        write!(socket, "data: {event}\n\n")?;
        socket.flush()?;
    }
    let finish = json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }] });
    write!(socket, "data: {finish}\n\n")?;
    if behaviour["break_after_finish"] != true {
        socket.write_all(b"data: [DONE]\n\n")?;
    }
    socket.flush()
}

fn fixture_name() -> String {
    concat!(module_path!(), "::vllm_fixture")
        .trim_start_matches("ade_core::")
        .to_owned()
}

/// The entrypoint of one fake build. The test harness runs the fixture test.
fn launcher(version: &str) -> (&'static str, String) {
    let bin = std::env::current_exe().unwrap();
    let bin = bin.to_str().unwrap();
    let test = fixture_name();
    if host_os() == HostOs::Windows {
        let bin = bin.replace('%', "%%");
        let script = format!(
            r#"@echo off
setlocal DisableDelayedExpansion
set "{FIXTURE_ARGS}=%*"
set "{FIXTURE_VERSION}={version}"
"{bin}" --exact "{test}" --ignored
exit /b %errorlevel%
"#
        );
        ("bin/ade-vllm.cmd", script.replace('\n', "\r\n"))
    } else {
        let bin = bin.replace('\'', "'\\''");
        let script = format!(
            r#"#!/bin/sh
export {FIXTURE_ARGS}="$*"
export {FIXTURE_VERSION}='{version}'
exec '{bin}' --exact '{test}' --ignored
"#
        );
        ("bin/ade-vllm", script)
    }
}

fn tar_archive(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o755);
    header.set_size(bytes.len() as u64);
    archive.append_data(&mut header, name, bytes).unwrap();
    archive.into_inner().unwrap().finish().unwrap()
}

/// One stored file in a zip, the package format on Windows.
fn zip_archive(name: &str, data: &[u8]) -> Vec<u8> {
    let name = name.as_bytes();
    let mut crc = flate2::Crc::new();
    crc.update(data);
    let sizes = [crc.sum(), data.len() as u32, data.len() as u32];
    let mut out = Vec::new();
    out.extend(0x0403_4b50u32.to_le_bytes());
    // Version needed, flags, stored, time and date.
    out.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    sizes
        .iter()
        .for_each(|value| out.extend(value.to_le_bytes()));
    out.extend((name.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(name);
    out.extend(data);
    let central = out.len();
    out.extend(0x0201_4b50u32.to_le_bytes());
    // Made by and needed (MS-DOS, 2.0), flags, stored, time and date.
    out.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    sizes
        .iter()
        .for_each(|value| out.extend(value.to_le_bytes()));
    out.extend((name.len() as u16).to_le_bytes());
    // Extra and comment lengths, disk, internal and external attributes, local header offset.
    out.extend([0; 16]);
    out.extend(name);
    let central_size = out.len() - central;
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0, 0, 0, 0, 1, 0, 1, 0]);
    out.extend((central_size as u32).to_le_bytes());
    out.extend((central as u32).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

/// Serves one archive to one download.
fn archive_server(extension: &str, bytes: Vec<u8>) -> url::Url {
    let length = bytes.len() as u64;
    serve_once(extension, length, std::io::Cursor::new(bytes))
}

fn serve_once(extension: &str, length: u64, mut body: impl Read + Send + 'static) -> url::Url {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!(
        "http://{}/fixture{extension}",
        listener.local_addr().unwrap()
    );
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
            "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        std::io::copy(&mut body, &mut socket).unwrap();
    });
    url.parse().unwrap()
}

struct Fixture {
    root: tempfile::TempDir,
    serving: VllmServing,
}

impl Fixture {
    fn new() -> Self {
        Self::with_data(DATA)
    }

    /// A fixture whose data folder is `data` inside a new temporary root.
    fn with_data(data: &str) -> Self {
        // The platform's runtime folder is short, as `$XDG_RUNTIME_DIR` is; the temporary folder
        // of macOS is not.
        let root = if host_os() == HostOs::Windows {
            tempfile::tempdir()
        } else {
            tempfile::tempdir_in("/tmp")
        }
        .unwrap();
        let platform = restarted_in(root.path(), data);
        let serving = VllmServing::new(&platform);
        Self { root, serving }
    }

    /// Stage a fake build through the store, as the reviewed one is.
    async fn install(&self, version: &str) {
        self.install_launcher(version, launcher(version)).await;
    }

    /// Stage a build whose entrypoint `name` is `script`, through the store.
    async fn install_launcher(&self, version: &str, (name, script): (&str, String)) {
        let (extension, bytes) = if host_os() == HostOs::Windows {
            (".zip", zip_archive(name, script.as_bytes()))
        } else {
            (".tar.gz", tar_archive(name, script.as_bytes()))
        };
        let pin = PackagePin {
            runtime: RUNTIME.into(),
            version: version.into(),
            os: host_os(),
            arch: std::env::consts::ARCH.into(),
            sha256: Sha256::digest(&bytes).into(),
            download_bytes: bytes.len() as u64,
            unpacked_limit: 1024 * 1024,
            executable: name.into(),
            url: archive_server(extension, bytes),
        };
        let job = self.serving.store.install(&Handle::current(), pin).unwrap();
        let progress = job.wait().await;
        assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    }

    /// The CPU path for the model folder `name`, with the fixture behaviour `behaviour`.
    fn settings(&self, name: &str, behaviour: &Value) -> VllmSettings {
        let model_directory = self.root.path().join(name);
        fs::create_dir_all(&model_directory).unwrap();
        fs::write(model_directory.join(BEHAVIOUR), behaviour.to_string()).unwrap();
        VllmSettings {
            model: MODEL.into(),
            model_directory,
            backend: EngineBackend::Rocm,
            requested: Placement {
                devices: Vec::new(),
                tensor_parallel: None,
            },
            placement: CheckedPlacement {
                tensor_parallel: TensorParallel::ONE,
                mask: DeviceMask::Cpu,
            },
            tool_parser: None,
        }
    }

    /// A launch of a tiny model on the card `device`, with the model folder `name`. With a screen
    /// it requires `TINY_REQUIRED` bytes of free memory.
    fn card_settings(&self, name: &str, device: &str) -> VllmSettings {
        let behaviour = json!({ "cards": "0", "max_model_len": 8192 });
        let mut settings = self.settings(name, &behaviour);
        let config = json!({ "num_hidden_layers": 1, "num_attention_heads": 1, "hidden_size": 1 });
        fs::write(
            settings.model_directory.join("config.json"),
            config.to_string(),
        )
        .unwrap();
        fs::write(
            settings.model_directory.join("model.safetensors"),
            [0; 1024],
        )
        .unwrap();
        settings.requested = Placement {
            devices: vec![device.into()],
            tensor_parallel: Some(1),
        };
        settings.placement.mask = DeviceMask::Cards(vec![0]);
        settings
    }

    /// Replaces the host's cards with the ones `read` gives at each reading.
    fn read_cards(&mut self, read: impl Fn() -> Vec<CardMemory> + Send + Sync + 'static) {
        self.serving.cards = Arc::new(move || Box::pin(std::future::ready(read())));
    }

    /// Replaces the two settings of local-engines.md 11.4 with what `read` gives at each reading.
    fn read_kept_free(&mut self, read: impl Fn() -> KeptFree + Send + Sync + 'static) {
        self.serving.kept_free = Arc::new(read);
    }

    fn slot(&self) -> PathBuf {
        self.serving.store.directory(RUNTIME).unwrap()
    }

    /// The private folder of the running launch. A ready launch leaves no older one.
    fn runtime(&self) -> PathBuf {
        let mut found = fs::read_dir(self.slot().join(STATE))
            .unwrap()
            .map(|entry| entry.unwrap().path());
        let runtime = found.next().unwrap();
        assert!(found.next().is_none());
        runtime
    }

    fn address(&self) -> SocketAddr {
        let origin = &self.serving.launch.as_ref().unwrap().service.origin;
        origin.strip_prefix("http://").unwrap().parse().unwrap()
    }

    fn running(&mut self) -> Option<String> {
        match self.serving.process() {
            ProcessState::Running { version } => Some(version),
            _ => None,
        }
    }
}

const GIB: u64 = 1024 * 1024 * 1024;
const LARGE_CARD: &str = "pci:0000:03:00.0";
const SMALL_CARD: &str = "pci:0000:43:00.0";
/// 1,024 bytes of weights, 4 bytes of cache for each of 4,096 tokens, 4 GiB to work and 4 GiB that
/// are kept free.
const TINY_REQUIRED: u64 = 1024 + 4 * 4096 + 8 * GIB;

/// A Radeon with a screen.
fn card(id: &str, total_bytes: u64, available_bytes: u64) -> CardMemory {
    CardMemory {
        id: id.into(),
        driver: CardDriver::Amdgpu,
        memory: Some(GpuMemory {
            total_bytes,
            available_bytes,
        }),
        may_have_screen: true,
    }
}

/// A core on the data of the fixture, as after a restart of core.
fn restarted(root: &Path) -> Platform {
    restarted_in(root, DATA)
}

fn restarted_in(root: &Path, data: &str) -> Platform {
    native(PlatformConfig {
        root_override: Some(root.join(data)),
        instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].to_owned()),
        ..Default::default()
    })
    .unwrap()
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

/// How many requests the fixture worker of this launch folder has read.
fn requests(runtime: &Path) -> usize {
    fs::read_to_string(runtime.join("requests"))
        .unwrap_or_default()
        .lines()
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cpu_launch_serves_streams_and_stops_its_whole_tree() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    let inventory = fixture.serving.store.inventory(RUNTIME).unwrap();
    assert_eq!(inventory.active.unwrap().version, FIRST);
    assert!(inventory.staged.is_none());

    // The key reaches the server only through its environment.
    let runtime = fixture.runtime();
    let key = fixture.serving.launch.as_ref().unwrap().service.key.clone();
    let args = fs::read_to_string(runtime.join("args")).unwrap();
    assert!(args.contains(&format!("--served-model-name {MODEL}")));
    for file in [runtime.join("args"), fixture.slot().join(PROFILE)] {
        assert!(!fs::read_to_string(file).unwrap().contains(&key));
    }
    assert_eq!(
        fixture.serving.saved_profile().unwrap(),
        Some(settings.saved_profile().unwrap())
    );

    let telemetry = fixture.serving.telemetry().await.unwrap();
    assert_eq!(telemetry.model, MODEL);
    assert_eq!(telemetry.readiness, ModelReadiness::Ready);
    assert!(telemetry.devices.is_empty());
    assert_eq!(telemetry.backend.backend, "cpu");
    assert_eq!(telemetry.backend.variant, FIRST);
    assert_eq!(telemetry.backend.platform, host_platform());
    assert_eq!(telemetry.backend.gpu, GpuStatus::VerificationPending);

    let mut pieces = Vec::new();
    let answer = fixture
        .serving
        .answer("hello", 16, |text| pieces.push(text.to_owned()))
        .await
        .unwrap();
    assert_eq!(pieces, ["first ", "second"]);
    assert_eq!(answer.text, "first second");
    assert_eq!(answer.end, AnswerEnd::Complete);

    let address = fixture.address();
    fixture.serving.stop().unwrap();
    assert!(refuses(address));
    assert_eq!(fixture.serving.process(), ProcessState::Stopped);
    assert!(!fixture.slot().join("process.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_launch_passes_its_share_and_keeps_the_context_length_the_server_reports() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, 20 * GIB)]);
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    let args = fs::read_to_string(fixture.runtime().join("args")).unwrap();
    assert!(args.ends_with("--gpu-memory-utilization 0.6458 --max-model-len auto"));
    assert_eq!(fixture.serving.context_tokens(), Some(8192));
    fixture.serving.stop().unwrap();
    assert_eq!(fixture.serving.context_tokens(), None);

    // On the CPU path the same argument is a share of the system memory.
    let settings = fixture.settings("cpu", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let args = fs::read_to_string(fixture.runtime().join("args")).unwrap();
    assert!(!args.contains("--gpu-memory-utilization") && !args.contains("--max-model-len"));
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_with_too_little_free_memory_is_refused_before_anything_is_written() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let saved = fixture.settings("model", &json!({}));
    fixture.serving.start(&saved).await.unwrap();
    fixture.serving.stop().unwrap();
    let runtime = fixture.runtime();

    let settings = fixture.card_settings("card", LARGE_CARD);
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, TINY_REQUIRED - 1)]);
    let shortage = ServingError::GpuMemoryShortage {
        device: LARGE_CARD.into(),
        required: TINY_REQUIRED,
        required_is_estimate: true,
        available: TINY_REQUIRED - 1,
        total: 24 * GIB,
    };
    // The memory never comes back, so the refusal also proves that the wait after the stop ends.
    assert_eq!(fixture.serving.start(&settings).await, Err(shortage));
    fixture.read_cards(Vec::new);
    let unknown = ServingError::GpuMemoryUnknown {
        device: LARGE_CARD.into(),
    };
    assert_eq!(fixture.serving.start(&settings).await, Err(unknown));

    assert_eq!(fixture.serving.process(), ProcessState::Stopped);
    // The folder of the first launch is still the only one.
    assert_eq!(fixture.runtime(), runtime);
    assert_eq!(
        fixture.serving.saved_profile().unwrap(),
        Some(saved.saved_profile().unwrap())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_free_memory_is_read_after_the_stop_until_the_old_server_has_given_its_own_back() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, 20 * GIB)]);
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    let old = fixture.address();
    let readings = AtomicUsize::new(0);
    fixture.read_cards(move || {
        // The driver still counts the memory at the first reading after the stop.
        let returned = refuses(old) && readings.fetch_add(1, Ordering::Relaxed) > 0;
        let free = if returned { 20 * GIB } else { GIB };
        vec![card(LARGE_CARD, 24 * GIB, free)]
    });

    let changed = fixture.card_settings("changed", LARGE_CARD);
    fixture.serving.apply(&changed).await.unwrap();
    assert_eq!(fixture.serving.launch.as_ref().unwrap().settings, changed);
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_launch_after_a_stop_takes_its_share_once_the_free_memory_has_stayed_for_a_second() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, 20 * GIB)]);
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();

    // The memory comes back in steps, the first of them is enough for a start, and the last one
    // comes after four readings without a change.
    let readings = AtomicUsize::new(0);
    fixture.read_cards(move || {
        let step = readings.fetch_add(1, Ordering::Relaxed).min(6);
        let free = [12, 16, 16, 16, 16, 16, 20][step] * GIB;
        vec![card(LARGE_CARD, 24 * GIB, free)]
    });
    fixture.serving.start(&settings).await.unwrap();
    let args = fs::read_to_string(fixture.runtime().join("args")).unwrap();
    assert!(args.contains("--gpu-memory-utilization 0.6458 "), "{args}");
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_over_the_total_memory_of_a_card_never_stops_the_running_server() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| {
        vec![
            card(LARGE_CARD, 24 * GIB, 20 * GIB),
            card(SMALL_CARD, 8 * GIB, 8 * GIB),
        ]
    });
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    // The second build leaves a previous one for the rollback.
    fixture.install(SECOND).await;
    fixture.serving.start(&settings).await.unwrap();
    let (address, runtime) = (fixture.address(), fixture.runtime());

    let too_large = fixture.card_settings("large", SMALL_CARD);
    let shortage = ServingError::GpuMemoryShortage {
        device: SMALL_CARD.into(),
        required: TINY_REQUIRED,
        required_is_estimate: true,
        available: 8 * GIB,
        total: 8 * GIB,
    };
    assert_eq!(
        fixture.serving.apply(&too_large).await,
        Err(shortage.clone())
    );
    assert_eq!(fixture.serving.rollback(&too_large).await, Err(shortage));
    assert_eq!(fixture.running().as_deref(), Some(SECOND));
    assert_eq!(fixture.address(), address);
    assert_eq!(fixture.runtime(), runtime);
    assert_eq!(
        fixture.serving.saved_profile().unwrap(),
        Some(settings.saved_profile().unwrap())
    );
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_that_breaks_off_after_the_finish_reason_is_interrupted() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({ "break_after_finish": true }));
    fixture.serving.start(&settings).await.unwrap();
    let mut pieces = Vec::new();
    let answer = fixture
        .serving
        .answer("hello", 16, |text| pieces.push(text.to_owned()))
        .await;
    assert_eq!(answer, Err(ServingError::Interrupted));
    assert_eq!(pieces, ["first ", "second"]);
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_crash_answers_fail_before_any_request_and_the_next_start_ends_the_orphan() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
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
    // The worker is still there, so the refusal came from core.
    assert!(!refuses(orphan));

    fixture.serving.start(&settings).await.unwrap();
    assert!(refuses(orphan));
    assert_ne!(fixture.runtime(), lost);
    assert!(!lost.exists());
    assert_eq!(
        fixture.serving.telemetry().await.unwrap().readiness,
        ModelReadiness::Ready
    );
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_core_restart_ends_the_server_and_its_worker_or_refuses_and_keeps_the_profile() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let (address, lost) = (fixture.address(), fixture.runtime());
    let worker: u32 = fs::read_to_string(lost.join("worker-pid"))
        .unwrap()
        .parse()
        .unwrap();
    let record = read_json(&fixture.slot().join("process.json")).unwrap();
    assert_eq!(record["state"], "recorded");
    let tree: RecordedTree = serde_json::from_value(record["tree"].clone()).unwrap();
    // The worker starts after the first record, so only the record taken at readiness has it.
    assert!(tree.members.iter().any(|member| member.pid == worker));

    // The core ends without a stop and a new one starts on the same data.
    fixture.serving.supervisor.end_without_stop();
    let platform = restarted(fixture.root.path());
    let lost_core = std::mem::replace(&mut fixture.serving, VllmServing::new(&platform));
    let saved = fixture.serving.saved_profile().unwrap();
    let changed = fixture.settings("changed", &json!({}));
    let result = fixture.serving.start(&changed).await;
    let refused: Result<(), ServingError> = Err(Failure::RecoveryRequired.into());
    if can_kill_recovery_survivors() {
        // Both ended by their recorded identities, and the containment decides the proof.
        assert!(refuses(address));
        let left = platform
            .processes
            .find_survivors(&[tree])
            .unwrap()
            .pop()
            .unwrap();
        assert!(left.exact.is_empty() && left.related.is_empty(), "{left:?}");
        if result.is_ok() {
            assert_eq!(
                fixture.serving.saved_profile().unwrap(),
                Some(changed.saved_profile().unwrap())
            );
            assert!(!lost.exists());
            fixture.serving.stop().unwrap();
        } else {
            assert_eq!(result, refused);
            assert_eq!(fixture.serving.saved_profile().unwrap(), saved);
        }
    } else {
        // No kill by PID: the server and its worker keep running and the start is refused.
        assert_eq!(result, refused);
        assert_eq!(fixture.serving.saved_profile().unwrap(), saved);
        assert_eq!(fixture.serving.process(), ProcessState::Stopped);
        assert!(!refuses(address));
        fs::write(lost.join("stop"), b"").unwrap();
        wait_until(|| refuses(address));
    }
    drop(lost_core);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_staged_build_that_fails_brings_the_active_build_back() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    fixture.install(BROKEN).await;

    assert_eq!(
        fixture.serving.start(&settings).await,
        Err(Failure::Readiness.into())
    );
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    let inventory = fixture.serving.store.inventory(RUNTIME).unwrap();
    assert_eq!(inventory.active.unwrap().version, FIRST);
    assert_eq!(inventory.staged.unwrap().version, BROKEN);
    assert_eq!(
        fixture.serving.telemetry().await.unwrap().backend.variant,
        FIRST
    );
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rollback_starts_the_previous_build_and_makes_it_active_once_ready() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    fixture.install(SECOND).await;
    fixture.serving.start(&settings).await.unwrap();
    assert_eq!(fixture.running().as_deref(), Some(SECOND));

    fixture.serving.rollback(&settings).await.unwrap();
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    let inventory = fixture.serving.store.inventory(RUNTIME).unwrap();
    assert_eq!(inventory.active.unwrap().version, FIRST);
    assert_eq!(inventory.previous.unwrap().version, SECOND);
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_that_fail_to_start_bring_the_previous_ones_back() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    // Another model answers on the port, which fails readiness at once.
    let rejected = fixture.settings("rejected", &json!({ "other_model": true }));
    assert_eq!(
        fixture.serving.apply(&rejected).await,
        Err(Failure::Readiness.into())
    );
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    assert_eq!(fixture.serving.launch.as_ref().unwrap().settings, settings);
    assert_eq!(
        fixture.serving.saved_profile().unwrap(),
        Some(settings.saved_profile().unwrap())
    );
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sockets_open_in_a_short_folder_that_ends_with_the_launch() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let sockets = fixture.serving.launch.as_ref().unwrap().sockets.clone();
    let name = Uuid::now_v7().hyphenated().to_string();
    assert_eq!(name.len(), SOCKET_NAME_LENGTH);
    // The slot folder of this data folder has no room for the socket (local-engines.md 5.1).
    let runtime = fixture.runtime();
    assert!(runtime.join(&name).as_os_str().len() > 107);
    assert!(sockets.starts_with(fixture.root.path().join("data prefix").join("run")));
    if host_os() != HostOs::Windows {
        // The server bound its socket there, and the folder takes another one.
        let bound = PathBuf::from(fs::read_to_string(runtime.join("socket")).unwrap());
        assert_eq!(bound.parent(), Some(sockets.as_path()));
        bind_unix_socket(&sockets.join(&name)).unwrap();
    }
    fixture.serving.stop().unwrap();
    assert!(!sockets.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_that_fail_with_no_launch_in_memory_bring_the_saved_profile_back_and_start_nothing()
 {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let rejected = fixture.settings("rejected", &json!({ "other_model": true }));
    // Nothing was saved before, so nothing stays saved.
    assert_eq!(
        fixture.serving.apply(&rejected).await,
        Err(Failure::Readiness.into())
    );
    assert_eq!(fixture.serving.saved_profile().unwrap(), None);

    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    assert_eq!(
        fixture.serving.apply(&rejected).await,
        Err(Failure::Readiness.into())
    );
    assert_eq!(fixture.running(), None);
    assert!(fixture.serving.launch.is_none());
    assert_eq!(
        fixture.serving.saved_profile().unwrap(),
        Some(settings.saved_profile().unwrap())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rollback_without_a_previous_build_refuses_and_leaves_the_server_running() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    let (address, runtime) = (fixture.address(), fixture.runtime());

    assert_eq!(
        fixture.serving.rollback(&settings).await,
        Err(Failure::PackageMissing.into())
    );
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    assert_eq!(fixture.address(), address);
    assert_eq!(fixture.runtime(), runtime);
    assert_eq!(
        fixture.serving.telemetry().await.unwrap().readiness,
        ModelReadiness::Ready
    );
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_settings_that_fail_on_a_staged_build_bring_the_previous_ones_back_on_the_active_build()
 {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let settings = fixture.settings("model", &json!({}));
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    fixture.install(BROKEN).await;
    // The staged build fails and the active one comes back with these settings.
    assert_eq!(
        fixture.serving.start(&settings).await,
        Err(Failure::Readiness.into())
    );

    let changed = fixture.settings("changed", &json!({}));
    assert_eq!(
        fixture.serving.apply(&changed).await,
        Err(Failure::Readiness.into())
    );
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    assert_eq!(fixture.serving.launch.as_ref().unwrap().settings, settings);
    assert_eq!(
        fixture.serving.saved_profile().unwrap(),
        Some(settings.saved_profile().unwrap())
    );
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_with_no_build_refuses_before_it_writes_the_profile() {
    let mut fixture = Fixture::new();
    let settings = fixture.settings("model", &json!({}));
    assert_eq!(
        fixture.serving.start(&settings).await,
        Err(Failure::PackageMissing.into())
    );
    assert_eq!(fixture.serving.saved_profile().unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_launch_that_fails_removes_its_socket_folder() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    let rejected = fixture.settings("rejected", &json!({ "other_model": true }));
    assert_eq!(
        fixture.serving.start(&rejected).await,
        Err(Failure::Readiness.into())
    );
    let runtime_folder = fixture.root.path().join("data prefix").join("run");
    let left: Vec<_> = fs::read_dir(runtime_folder)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The upstream CPU smoke job of the vLLM package workflow runs this with its vLLM 0.34.0+cpu and
/// the tiny model of `scripts/ci/vllm/cpu-smoke.py` (local-engines.md 5.1): the build's launcher
/// only runs that vLLM, the adapter starts it with its own arguments and environment, one answer
/// comes over the API and the whole tree stops.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the upstream vLLM CPU smoke job supplies vLLM and the tiny model"]
async fn a_real_vllm_on_the_cpu_answers_once_through_the_adapter_and_stops() {
    let variable = |name: &str| std::env::var(name).expect(name);
    let quoted = |text: &str| text.replace('\'', "'\\''");
    // PyTorch does not quote the paths of the compiler command it builds while it warms up, so
    // the real server needs a data folder without a space.
    let mut fixture = Fixture::with_data(REAL_DATA);
    // Core starts the server without its output, so the launcher keeps it in the case's own
    // folder, with the launch's key beside it for the case to cut out.
    let output = fixture.root.path().join("vllm-output.log");
    let key_file = fixture.root.path().join("vllm-key");
    // The CPU build's own variables belong to this launcher, not to the adapter.
    let script = format!(
        "#!/bin/sh\n\
         export VLLM_CPU_KVCACHE_SPACE=1 VLLM_CPU_OMP_THREADS_BIND=auto\n\
         (umask 077 && printf '%s' \"$VLLM_API_KEY\" > '{key}')\n\
         exec '{command}' \"$@\" > '{output}' 2>&1\n",
        key = quoted(key_file.to_str().expect("a UTF-8 case folder")),
        command = quoted(&variable("ADE_VLLM_COMMAND")),
        output = quoted(output.to_str().expect("a UTF-8 case folder")),
    );
    fixture
        .install_launcher(FIRST, ("bin/ade-vllm", script))
        .await;
    let mut settings = fixture.settings("model", &json!({}));
    settings.model = "ade-cpu-smoke".into();
    settings.model_directory = variable("ADE_VLLM_MODEL").into();
    let started = fixture.serving.start(&settings).await;
    if started.is_err() {
        // The server's own last words say why it ended, without the key.
        let text = String::from_utf8_lossy(&fs::read(&output).unwrap_or_default()).into_owned();
        let lines: Vec<&str> = text.lines().collect();
        let mut tail = lines[lines.len().saturating_sub(200)..].join("\n");
        let key = fs::read_to_string(&key_file).unwrap_or_default();
        if !key.is_empty() {
            tail = tail.replace(&key, "[key]");
        }
        eprintln!("The last 200 lines of the vLLM output:\n{tail}");
    }
    started.unwrap();
    let sockets = fixture.serving.launch.as_ref().unwrap().sockets.clone();
    fixture
        .serving
        .answer("one two three", 4, |_| {})
        .await
        .unwrap();
    // The real engine starts its own processes: none of the recorded tree outlives the stop.
    let record = read_json(&fixture.slot().join("process.json")).unwrap();
    assert_eq!(record["state"], "recorded");
    let tree: RecordedTree = serde_json::from_value(record["tree"].clone()).unwrap();
    fixture.serving.stop().unwrap();
    assert_eq!(fixture.serving.process(), ProcessState::Stopped);
    let left = restarted_in(fixture.root.path(), REAL_DATA)
        .processes
        .find_survivors(&[tree])
        .unwrap()
        .pop()
        .unwrap();
    assert!(left.exact.is_empty() && left.related.is_empty(), "{left:?}");
    assert!(!sockets.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn apply_and_rollback_read_the_kept_free_values_once_for_the_check_and_the_launch() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, 20 * GIB)]);
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    // The second build leaves a previous one for the rollback.
    fixture.install(SECOND).await;
    fixture.serving.start(&settings).await.unwrap();
    // Every reading after the first of a command says more than the card holds, as if the person
    // raised the value while the command runs: only a second reading could refuse the launch.
    let readings = Arc::new(AtomicUsize::new(0));
    let counted = readings.clone();
    fixture.read_kept_free(move || {
        if counted.fetch_add(1, Ordering::Relaxed) == 0 {
            KeptFree::default()
        } else {
            KeptFree {
                with_screen: 64 * GIB,
                without_screen: 64 * GIB,
            }
        }
    });

    let changed = fixture.card_settings("changed", LARGE_CARD);
    fixture.serving.apply(&changed).await.unwrap();
    assert_eq!(fixture.serving.launch.as_ref().unwrap().settings, changed);
    assert_eq!(readings.load(Ordering::Relaxed), 1);

    readings.store(0, Ordering::Relaxed);
    fixture.serving.rollback(&settings).await.unwrap();
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    assert_eq!(readings.load(Ordering::Relaxed), 1);
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_start_takes_the_saved_kept_free_value() {
    use crate::settings::{GPU_KEPT_FREE_WITH_SCREEN, PREFERENCES_FILE};

    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, 20 * GIB)]);
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    let args = fs::read_to_string(fixture.runtime().join("args")).unwrap();
    // The default keeps 4 GiB free on a card that may have a screen.
    assert!(args.contains("--gpu-memory-utilization 0.6458 "), "{args}");

    let state = fixture.serving.paths.dirs().state.clone();
    fs::create_dir_all(&state).unwrap();
    let saved = json!({ GPU_KEPT_FREE_WITH_SCREEN: 0 });
    fs::write(state.join(PREFERENCES_FILE), saved.to_string()).unwrap();
    // The running server keeps its share (local-engines.md 11.4).
    assert!(matches!(
        fixture.serving.process(),
        ProcessState::Running { .. }
    ));
    fixture.serving.stop().unwrap();

    fixture.serving.start(&settings).await.unwrap();
    let args = fs::read_to_string(fixture.runtime().join("args")).unwrap();
    // (20 GiB free - 0.5 GiB before the snapshot) / 24 GiB, with nothing kept free.
    assert!(args.contains("--gpu-memory-utilization 0.8125 "), "{args}");
    fixture.serving.stop().unwrap();
}

/// Every reading after the first gives nothing kept free, as if the person lowered both values
/// while the command ran.
fn lowered_after_the_first_reading(fixture: &mut Fixture) {
    let readings = AtomicUsize::new(0);
    fixture.read_kept_free(move || {
        if readings.fetch_add(1, Ordering::Relaxed) == 0 {
            KeptFree::default()
        } else {
            KeptFree {
                with_screen: 0,
                without_screen: 0,
            }
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn the_active_build_that_starts_again_after_a_failed_staged_build_reads_the_values_anew() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, 20 * GIB)]);
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    fixture.serving.stop().unwrap();
    fixture.install(BROKEN).await;
    lowered_after_the_first_reading(&mut fixture);

    assert_eq!(
        fixture.serving.start(&settings).await,
        Err(Failure::Readiness.into())
    );
    assert_eq!(fixture.running().as_deref(), Some(FIRST));
    let args = fs::read_to_string(fixture.runtime().join("args")).unwrap();
    // (20 GiB free - 0.5 GiB before the snapshot) / 24 GiB: the second reading keeps nothing free,
    // where the first kept 4 GiB (local-engines.md 11.4).
    assert!(args.contains("--gpu-memory-utilization 0.8125 "), "{args}");
    fixture.serving.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_previous_settings_that_start_again_after_failed_ones_read_the_values_anew() {
    let mut fixture = Fixture::new();
    fixture.install(FIRST).await;
    fixture.read_cards(|| vec![card(LARGE_CARD, 24 * GIB, 20 * GIB)]);
    let settings = fixture.card_settings("model", LARGE_CARD);
    fixture.serving.start(&settings).await.unwrap();
    // Another model answers on the port, which fails readiness at once.
    let rejected = fixture.card_settings("rejected", LARGE_CARD);
    let behaviour = json!({ "cards": "0", "max_model_len": 8192, "other_model": true });
    fs::write(
        rejected.model_directory.join(BEHAVIOUR),
        behaviour.to_string(),
    )
    .unwrap();
    lowered_after_the_first_reading(&mut fixture);

    assert_eq!(
        fixture.serving.apply(&rejected).await,
        Err(Failure::Readiness.into())
    );
    assert_eq!(fixture.serving.launch.as_ref().unwrap().settings, settings);
    let args = fs::read_to_string(fixture.runtime().join("args")).unwrap();
    // The first reading kept 4 GiB free for the check and the rejected launch; the previous
    // settings start with the second one (local-engines.md 11.4).
    assert!(args.contains("--gpu-memory-utilization 0.8125 "), "{args}");
    fixture.serving.stop().unwrap();
}
