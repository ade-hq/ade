use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
};

use ade_platform::PlatformConfig;
use flate2::{Compression, Crc, write::GzEncoder};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt},
    net::TcpListener as AsyncListener,
};

use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::{
    local_models::Registry,
    runtime_packages::{InstallPhase, Qualification},
    wire::local_models::Action,
};

const MODEL: &str = "Fixture model";
const FIRST: &str = "fixture-00001-of-00002.gguf";
const SECOND: &str = "fixture-00002-of-00002.gguf";

#[test]
#[ignore = "launched as the supervised llama-server fixture"]
fn serve_fixture() {
    let args = std::env::var("LLAMA_FIXTURE_ARGS").ok();
    let values = |flag: &str| {
        if let Some(args) = &args {
            let mut args = args.lines();
            assert!(args.any(|arg| arg == flag));
            args.next().unwrap().to_owned()
        } else {
            std::env::var(format!("LLAMA_FIXTURE_{flag}")).unwrap()
        }
    };
    assert_eq!(values("--host"), "127.0.0.1");
    assert_eq!(values("--alias"), MODEL);
    assert_eq!(values("--ctx-size"), "4096");
    let webui_disabled = match &args {
        Some(args) => args.lines().any(|arg| arg == "--no-webui"),
        None => std::env::var_os("LLAMA_FIXTURE_--no-webui").is_some(),
    };
    assert!(webui_disabled);
    let model_arg = values("--model");
    let model_path = Path::new(&model_arg);
    assert!(model_path.ends_with(FIRST));
    assert_eq!(std::fs::read(model_path).unwrap(), b"fixture first");
    assert_eq!(
        std::fs::read(model_path.with_file_name(SECOND)).unwrap(),
        b"fixture second"
    );
    if host_os() != HostOs::Windows {
        assert!(Path::new("fixture/libmodel.so").is_file());
    }

    let build = std::env::var("LLAMA_FIXTURE_BUILD").unwrap();
    let auth = format!("Bearer {}", std::env::var("LLAMA_API_KEY").unwrap());
    let listener = TcpListener::bind((
        Ipv4Addr::LOCALHOST,
        values("--port").parse::<u16>().unwrap(),
    ))
    .unwrap();
    listener.set_nonblocking(true).unwrap();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    // A start that hangs: the port is taken and nobody answers. The process holds the lock of
    // its file for as long as it lives.
    let hang = home.join(format!("hang-{build}"));
    let life = std::fs::File::create(home.join("life")).unwrap();
    if hang.exists() {
        life.lock().unwrap();
        while hang.exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let crash = PathBuf::from(std::env::var_os("HOME").unwrap()).join("crash");
    while !crash.exists() {
        match listener.accept() {
            Ok((socket, _)) => {
                // Windows and macOS sockets inherit the listener's non-blocking mode.
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut stream = BufReader::new(socket);
                let mut first = String::new();
                if stream.read_line(&mut first).unwrap_or(0) == 0 {
                    continue;
                }
                let mut authenticated = false;
                loop {
                    let mut header = String::new();
                    if stream.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':')
                        && name.eq_ignore_ascii_case("authorization")
                    {
                        authenticated = value.trim() == auth;
                    }
                }
                // The model has answered, and its card report is held back.
                if first.contains("/models/sse") && home.join("hold-report").exists() {
                    std::fs::write(home.join("report-asked"), []).unwrap();
                    while home.join("hold-report").exists() {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                let (status, content_type, body) = match (
                    authenticated,
                    first.split_ascii_whitespace().nth(1),
                ) {
                    (true, Some("/props")) => (
                        "200 OK",
                        "application/json",
                        json!({
                            "build_info": format!("{build}-fixture"),
                            "model_alias": MODEL,
                            "model_path": model_path,
                        })
                        .to_string(),
                    ),
                    (true, Some("/models/sse")) => (
                        "200 OK",
                        "text/event-stream",
                        format!(
                            "data: {{\"data\":{{\"status\":\"loading\"}}}}\n\ndata: {}\n\n",
                            json!({
                                "event": "status_change",
                                "data": {
                                    "status": "loaded",
                                    "memory": { "devices": [
                                        { "kind": "device", "model": 100, "context": 4, "compute": 2 },
                                        { "kind": "device", "model": 80, "context": 3, "compute": 2 },
                                        { "kind": "device", "model": 0, "context": 0, "compute": 0 },
                                        { "kind": "host", "model": 20, "context": 0, "compute": 0 },
                                    ] }
                                }
                            })
                        ),
                    ),
                    _ => ("401 Unauthorized", "application/json", "{}".into()),
                };
                let _ = write!(
                    stream.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("llama-server fixture accept: {error}"),
        }
    }
    std::process::exit(37);
}

async fn download_url(path: &str, body: Vec<u8>, pause: bool) -> url::Url {
    let listener = AsyncListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/{path}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio::io::BufReader::new(socket);
        loop {
            let mut line = String::new();
            if socket.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket
            .get_mut()
            .write_all(headers.as_bytes())
            .await
            .unwrap();
        if pause {
            socket.get_mut().write_all(&body[..1]).await.unwrap();
            let _ = socket.read_line(&mut String::new()).await;
        } else {
            socket.get_mut().write_all(&body).await.unwrap();
        }
    });
    url.parse().unwrap()
}

async fn package(version: &str, advertised: &str) -> PackagePin {
    package_with_pause(version, advertised, false).await
}

async fn package_with_pause(version: &str, advertised: &str, pause: bool) -> PackagePin {
    let bin = std::env::current_exe().unwrap();
    let test = concat!(module_path!(), "::serve_fixture").trim_start_matches("ade_core::");
    let bin = bin.to_str().unwrap();
    let (archive, archive_name, executable) = if host_os() == HostOs::Windows {
        let executable = "fixture/llama-server.cmd";
        let bin = bin.replace('%', "%%");
        let script = format!(
            r#"@echo off
setlocal DisableDelayedExpansion
set "LLAMA_FIXTURE_BUILD={advertised}"
:args
if "%~1"=="" goto run
if "%~1"=="--no-webui" (
  set "LLAMA_FIXTURE_--no-webui=1"
) else if "%~1"=="--log-disable" (
  set "LLAMA_FIXTURE_--log-disable=1"
) else (
  set "LLAMA_FIXTURE_%~1=%~2"
  shift
)
shift
goto args
:run
"{bin}" --exact "{test}" --ignored
exit /b %errorlevel%
"#
        )
        .replace('\n', "\r\n");
        (
            zip_fixture(executable, script.as_bytes()),
            "fixture.zip",
            executable,
        )
    } else {
        (
            tar_fixture(bin, test, advertised),
            "fixture.tar.gz",
            "fixture/llama-server",
        )
    };
    PackagePin {
        runtime: LLAMA_SLOT.into(),
        version: version.into(),
        os: host_os(),
        arch: std::env::consts::ARCH.into(),
        sha256: Sha256::digest(&archive).into(),
        download_bytes: archive.len() as u64,
        url: download_url(archive_name, archive, pause).await,
        unpacked_limit: 64 * 1024,
        executable: executable.into(),
    }
}

fn tar_fixture(bin: &str, test: &str, advertised: &str) -> Vec<u8> {
    let bin = bin.replace('\'', "'\\''");
    let script = format!(
        "#!/bin/sh\nexport LLAMA_FIXTURE_BUILD='{advertised}'\nLLAMA_FIXTURE_ARGS=$(printf '%s\\n' \"$@\")\nexport LLAMA_FIXTURE_ARGS\nexec '{bin}' --exact '{test}' --ignored\n"
    );
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, bytes, mode) in [
        ("fixture/llama-server", script.as_bytes(), 0o755),
        ("fixture/libmodel.so.1.2", b"library".as_slice(), 0o644),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(mode);
        header.set_size(bytes.len() as u64);
        archive.append_data(&mut header, name, bytes).unwrap();
    }
    for (name, target) in [
        ("fixture/libmodel.so", "libmodel.so.1"),
        ("fixture/libmodel.so.1", "libmodel.so.1.2"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        archive.append_link(&mut header, name, target).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

fn zip_fixture(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut crc = Crc::new();
    crc.update(bytes);
    let name_len = u16::try_from(name.len()).unwrap();
    let size = u32::try_from(bytes.len()).unwrap();
    let mut zip = Vec::new();
    let write_metadata = |zip: &mut Vec<u8>| {
        for value in [crc.sum(), size, size] {
            zip.extend(value.to_le_bytes());
        }
        zip.extend(name_len.to_le_bytes());
    };
    zip.extend(0x0403_4b50u32.to_le_bytes());
    zip.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    write_metadata(&mut zip);
    zip.extend(0u16.to_le_bytes()); // extra data length
    zip.extend(name.as_bytes());
    zip.extend(bytes);

    let central_offset = u32::try_from(zip.len()).unwrap();
    zip.extend(0x0201_4b50u32.to_le_bytes());
    zip.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    write_metadata(&mut zip);
    zip.extend([0u8; 16]); // lengths, flags, attributes and local header offset
    zip.extend(name.as_bytes());
    let central_size = u32::try_from(zip.len()).unwrap() - central_offset;
    zip.extend(0x0605_4b50u32.to_le_bytes());
    zip.extend([0, 0, 0, 0, 1, 0, 1, 0]); // one entry on one disk
    zip.extend(central_size.to_le_bytes());
    zip.extend(central_offset.to_le_bytes());
    zip.extend(0u16.to_le_bytes()); // comment length
    zip
}

async fn weights(pause: bool, bad_digest: bool) -> &'static [Profile] {
    let mut files = Vec::new();
    for (name, bytes) in [
        (FIRST, b"fixture first".as_slice()),
        (SECOND, b"fixture second".as_slice()),
    ] {
        let mut sha256: [u8; 32] = Sha256::digest(bytes).into();
        if bad_digest && name == SECOND {
            sha256[0] ^= 1;
        }
        files.push(ModelFile {
            name: name.into(),
            url: download_url(name, bytes.to_vec(), pause && name == SECOND).await,
            bytes: bytes.len() as u64,
            sha256,
        });
    }
    Box::leak(Box::new([Profile {
        name: MODEL.into(),
        pin: ModelPin {
            id: "fixture".into(),
            files,
        },
        model: FIRST.into(),
        projector: None,
        context_tokens: 4096,
    }]))
}

fn platform(root: &Path) -> Platform {
    ade_platform::native(PlatformConfig {
        root_override: Some(root.to_owned()),
        instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].to_owned()),
        ..Default::default()
    })
    .unwrap()
}

fn command(registry: &Registry, platform: &Platform, command: LlamaCommand) {
    registry
        .action(
            &Handle::current(),
            &platform.machine_load,
            &Action::Llama { command },
        )
        .unwrap();
}

#[track_caller]
fn wait_for(
    registry: &Registry,
    expected: impl Fn(&LlamaView) -> bool,
) -> impl Future<Output = LlamaView> {
    wait_within(registry, Duration::from_secs(12), expected)
}

/// A wait that runs out names the line that called it and the last view it saw.
#[track_caller]
fn wait_within(
    registry: &Registry,
    bound: Duration,
    expected: impl Fn(&LlamaView) -> bool,
) -> impl Future<Output = LlamaView> {
    let caller = std::panic::Location::caller();
    async move {
        let mut last = None;
        let reached = tokio::time::timeout(bound, async {
            loop {
                let view = registry.view().llama.flatten().unwrap();
                if expected(&view) {
                    return view;
                }
                last = Some(view);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        reached.unwrap_or_else(|_| {
            panic!(
                "llama-server fixture did not reach the state expected at {caller} within {bound:?}, last seen: {}",
                serde_json::to_string(&last).unwrap()
            )
        })
    }
}

async fn install(registry: &mut Registry, platform: &Platform, pin: PackagePin) {
    registry.llama.as_mut().unwrap().pin = pin;
    command(registry, platform, LlamaCommand::Install);
    wait_for(registry, |view| {
        view.runtime
            .install
            .as_ref()
            .is_some_and(|job| job.phase == InstallPhase::Installed)
    })
    .await;
}

fn running(view: &LlamaView, version: &str) -> bool {
    matches!(&view.runtime.process, ProcessState::Running { version: current } if current == version)
}

#[tokio::test]
async fn install_start_stop_restart_after_crash_and_rollback() {
    if Store::qualification() == Qualification::Unqualified {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("b1", "b1").await;
    let mut llama = Llama::with_pin(&platform, pin.clone());
    llama.profiles = weights(false, false).await;
    let mut registry = Registry {
        llama: Some(llama),
        ..Registry::default()
    };
    assert!(
        registry
            .view()
            .llama
            .flatten()
            .unwrap()
            .disk_available_bytes
            .is_some()
    );
    install(&mut registry, &platform, pin).await;
    command(
        &registry,
        &platform,
        LlamaCommand::Download {
            model: MODEL.into(),
        },
    );
    wait_for(&registry, |view| view.models[0].installed).await;
    wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.phase == InstallPhase::Installed)
    })
    .await;
    let start = || LlamaCommand::Start {
        model: MODEL.into(),
    };
    command(&registry, &platform, start());
    let first = wait_for(&registry, |view| running(view, "b1")).await;
    let active = first.running.unwrap();
    let endpoint = url::Url::parse(&active.endpoint).unwrap();
    assert_eq!(endpoint.host_str(), Some("127.0.0.1"));
    assert!(endpoint.port().is_some());
    assert_eq!(endpoint.path(), "/v1");
    assert_eq!(active.gpus.as_deref(), Some([1, 2].as_slice()));

    let crash = registry.llama.as_ref().unwrap().home.join("crash");
    std::fs::write(&crash, []).unwrap();
    let crashed = wait_for(&registry, |view| {
        matches!(view.runtime.process, ProcessState::Crashed { .. })
    })
    .await;
    assert!(crashed.running.is_none());
    std::fs::remove_file(crash).unwrap();
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    command(&registry, &platform, LlamaCommand::Stop);
    wait_for(&registry, |view| {
        view.runtime.transition.is_none() && view.loaded_model.is_none()
    })
    .await;

    install(&mut registry, &platform, package("b2", "b2").await).await;
    command(
        &registry,
        &platform,
        LlamaCommand::Activate {
            model: MODEL.into(),
        },
    );
    wait_for(&registry, |view| {
        running(view, "b2") && view.runtime.can_rollback
    })
    .await;
    command(
        &registry,
        &platform,
        LlamaCommand::Rollback {
            model: MODEL.into(),
        },
    );
    let previous = wait_for(&registry, |view| running(view, "b1")).await;
    assert_eq!(previous.runtime.installed_version.as_deref(), Some("b1"));

    command(&registry, &platform, LlamaCommand::Stop);
    wait_for(&registry, |view| view.runtime.transition.is_none()).await;
    install(&mut registry, &platform, package("b3", "wrong").await).await;
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    command(
        &registry,
        &platform,
        LlamaCommand::Activate {
            model: MODEL.into(),
        },
    );
    let fallback = wait_for(&registry, |view| {
        running(view, "b1") && view.runtime.failure == Some(Failure::Readiness)
    })
    .await;
    assert!(fallback.runtime.staged_version.is_none());
    command(&registry, &platform, LlamaCommand::Stop);
    wait_for(&registry, |view| view.runtime.transition.is_none()).await;
}

#[tokio::test]
async fn engine_install_from_a_model_can_be_cancelled_and_retried() {
    if Store::qualification() == Qualification::Unqualified {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package_with_pause("b1", "b1", true).await;
    let mut llama = Llama::with_pin(&platform, pin);
    llama.profiles = weights(false, false).await;
    let mut registry = Registry {
        llama: Some(llama),
        ..Registry::default()
    };
    let download = || LlamaCommand::Download {
        model: MODEL.into(),
    };
    command(&registry, &platform, download());
    let fetching = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.downloaded_bytes == 1)
    })
    .await;
    assert_eq!(fetching.download.unwrap().installing_engine, Some(true));
    assert!(fetching.runtime.install.is_none());
    command(&registry, &platform, LlamaCommand::CancelDownload);
    let cancelled = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.phase == InstallPhase::Cancelled)
    })
    .await;
    assert!(cancelled.runtime.staged_version.is_none());
    assert!(!cancelled.models[0].installed);

    let mut wrong_digest = package("b1", "b1").await;
    wrong_digest.sha256[0] ^= 1;
    registry.llama.as_mut().unwrap().pin = wrong_digest;
    command(&registry, &platform, download());
    let failed = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.failure == Some(Failure::DigestMismatch))
    })
    .await;
    assert_eq!(failed.download.unwrap().installing_engine, Some(true));
    assert!(failed.runtime.staged_version.is_none());
    assert!(!failed.models[0].installed);

    let pin = package("b1", "b1").await;
    let engine_bytes = pin.download_bytes;
    let llama = registry.llama.as_mut().unwrap();
    llama.pin = pin;
    let total = engine_bytes + llama.profiles[0].pin.bytes();
    command(&registry, &platform, download());
    let ready = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.phase == InstallPhase::Installed)
    })
    .await;
    assert_eq!(ready.runtime.staged_version.as_deref(), Some("b1"));
    assert!(ready.models[0].installed);
    let transfer = ready.download.unwrap();
    assert_eq!(transfer.installing_engine, None);
    assert_eq!(transfer.progress.total_bytes, total);
    assert_eq!(transfer.progress.downloaded_bytes, total);
}

#[tokio::test]
async fn cancel_or_bad_shard_never_publishes_partial_weights() {
    if Store::qualification() == Qualification::Unqualified {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("b1", "b1").await;
    let engine_bytes = pin.download_bytes;
    let mut llama = Llama::with_pin(&platform, pin);
    llama.profiles = weights(true, false).await;
    let weight_bytes = llama.profiles[0].pin.bytes();
    let mut registry = Registry {
        llama: Some(llama),
        ..Registry::default()
    };
    let download = || LlamaCommand::Download {
        model: MODEL.into(),
    };
    command(&registry, &platform, download());
    let fetching = wait_for(&registry, |view| {
        view.download.as_ref().is_some_and(|job| {
            job.installing_engine.is_none()
                && job.progress.downloaded_bytes == engine_bytes + b"fixture first".len() as u64 + 1
        })
    })
    .await;
    assert_eq!(
        fetching.download.unwrap().progress.total_bytes,
        engine_bytes + weight_bytes
    );
    command(&registry, &platform, LlamaCommand::CancelDownload);
    let cancelled = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.phase == InstallPhase::Cancelled)
    })
    .await;
    assert!(!cancelled.models[0].installed);
    assert_eq!(cancelled.runtime.staged_version.as_deref(), Some("b1"));

    registry.llama.as_mut().unwrap().profiles = weights(false, true).await;
    command(&registry, &platform, download());
    let failed = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.failure == Some(Failure::DigestMismatch))
    })
    .await;
    assert!(!failed.models[0].installed);
    let transfer = failed.download.unwrap();
    assert_eq!(transfer.installing_engine, None);
    assert_eq!(transfer.progress.total_bytes, weight_bytes);
}

#[test]
fn only_a_cpu_launch_offloads_to_no_device() {
    let profile = Box::leak(Box::new(Profile {
        name: MODEL.into(),
        pin: ModelPin {
            id: "fixture".into(),
            files: Vec::new(),
        },
        model: FIRST.into(),
        projector: Some("mmproj-fixture.gguf".into()),
        context_tokens: 4096,
    }));
    let mut loaded = Loaded {
        profile,
        weights: PathBuf::from("weights"),
        running: None,
        cpu_only: false,
        key: String::new(),
    };
    let device = |arguments: &[OsString]| {
        arguments
            .windows(2)
            .find(|pair| pair[0] == "--device")
            .map(|pair| pair[1].clone())
    };
    let default = loaded.arguments(8080);
    assert_eq!(device(&default), None);

    loaded.cpu_only = true;
    let cpu = loaded.arguments(8080);
    assert_eq!(device(&cpu), Some(OsString::from("none")));
    assert_eq!(
        cpu.iter()
            .filter(|argument| *argument == "--device")
            .count(),
        1
    );
    assert_eq!(&cpu[..default.len()], default.as_slice());
}

#[tokio::test]
async fn an_archive_for_another_platform_is_refused() {
    if Store::qualification() == Qualification::Unqualified {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let host = package("b1", "b1").await;
    let other_arch = if std::env::consts::ARCH == "x86_64" {
        "aarch64"
    } else {
        "x86_64"
    };
    let foreign = [
        (HostOs::Linux, "x86_64"),
        (HostOs::Macos, "aarch64"),
        (HostOs::Windows, "x86_64"),
        (host_os(), other_arch),
    ]
    .into_iter()
    .filter(|&(os, arch)| os != host_os() || arch != std::env::consts::ARCH);
    for (os, arch) in foreign {
        let pin = PackagePin {
            os,
            arch: arch.into(),
            ..host.clone()
        };
        let mut llama = Llama::with_pin(&platform, pin);
        llama.profiles = weights(false, false).await;
        let registry = Registry {
            llama: Some(llama),
            ..Registry::default()
        };
        command(&registry, &platform, LlamaCommand::Install);
        let refused = wait_for(&registry, |view| view.runtime.failure.is_some()).await;
        assert_eq!(refused.runtime.failure, Some(Failure::InvalidPin));
        assert!(refused.runtime.install.is_none());
        assert_eq!(refused.runtime.installed_version, None);
        assert_eq!(refused.runtime.staged_version, None);

        command(
            &registry,
            &platform,
            LlamaCommand::Download {
                model: MODEL.into(),
            },
        );
        let refused = wait_for(&registry, |view| {
            view.download
                .as_ref()
                .is_some_and(|job| job.progress.failure.is_some())
        })
        .await;
        let transfer = refused.download.unwrap();
        assert_eq!(transfer.installing_engine, Some(true));
        assert_eq!(transfer.progress.failure, Some(Failure::InvalidPin));
        assert!(!refused.models[0].installed);
        assert_eq!(refused.runtime.staged_version, None);
    }
}

/// An Apache-2.0 model of 135M parameters from the llama.cpp project's own repository, small
/// enough for the CPU of a hosted runner.
const SMALL_MODEL: &str = "SmolLM2 135M";
const SMALL_URL: &str = "https://huggingface.co/ggml-org/SmolLM2-135M-GGUF/resolve/1076b85d135017971845b19b8d07df1479155988/SmolLM2-135M-Q4_K_M.gguf";
const SMALL_FILE: &str = "SmolLM2-135M-Q4_K_M.gguf";
const SMALL_BYTES: u64 = 101_016_128;
const SMALL_SHA256: &str = "e3131339bf4e8065265593d4fd8f7bb7ff2d3abff1edb5618aa1197b89cad9f5";
/// Engine and weights transfer from GitHub and Hugging Face to a hosted runner.
const DOWNLOAD_BOUND: Duration = Duration::from_secs(10 * 60);

// The real pinned engine of this host with a small pinned GGUF, launched on the CPU only. A
// workflow step runs it on Linux, macOS and Windows; the unit tests never do.
#[tokio::test]
#[ignore = "downloads the pinned llama.cpp archive and a small GGUF model"]
async fn real_small_pinned_gguf_streams_an_answer_on_the_cpu() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let mut llama = Llama::new(&platform).expect("a reviewed llama.cpp archive for this host");
    let version = llama.pin.version.clone();
    llama.profiles = Box::leak(Box::new([Profile {
        name: SMALL_MODEL.into(),
        pin: ModelPin {
            id: SMALL_SHA256.into(),
            files: vec![ModelFile {
                name: SMALL_FILE.into(),
                url: SMALL_URL.parse().unwrap(),
                bytes: SMALL_BYTES,
                sha256: hex::decode(SMALL_SHA256).unwrap().try_into().unwrap(),
            }],
        },
        model: SMALL_FILE.into(),
        projector: None,
        context_tokens: CONTEXT_TOKENS,
    }]));
    llama.cpu_only = true;
    let registry = Registry {
        llama: Some(llama),
        ..Registry::default()
    };

    command(
        &registry,
        &platform,
        LlamaCommand::Download {
            model: SMALL_MODEL.into(),
        },
    );
    let downloaded = wait_within(&registry, DOWNLOAD_BOUND, |view| {
        view.download.as_ref().is_some_and(|job| {
            matches!(
                job.progress.phase,
                InstallPhase::Installed | InstallPhase::Failed | InstallPhase::Cancelled
            )
        })
    })
    .await;
    assert_eq!(
        downloaded.download.unwrap().progress.phase,
        InstallPhase::Installed
    );
    assert!(downloaded.models[0].installed);
    assert_eq!(downloaded.runtime.staged_version.as_ref(), Some(&version));

    command(
        &registry,
        &platform,
        LlamaCommand::Start {
            model: SMALL_MODEL.into(),
        },
    );
    let started = wait_within(
        &registry,
        MODEL_READY_BOUND + Duration::from_secs(30),
        |view| view.runtime.transition.is_none(),
    )
    .await;
    assert!(running(&started, &version), "{:?}", started.runtime.failure);
    assert_eq!(started.runtime.failure, None);
    let running_view = started.running.unwrap();
    // No device holds model, context or compute memory: the CPU serves the model.
    assert_eq!(running_view.gpus.as_deref(), Some([].as_slice()));
    let key = registry
        .llama
        .as_ref()
        .unwrap()
        .activity
        .lock()
        .unwrap()
        .loaded
        .as_ref()
        .unwrap()
        .key
        .clone();

    let mut response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{}/completions", running_view.endpoint))
        .bearer_auth(&key)
        .timeout(Duration::from_secs(120))
        .json(&json!({
            "model": SMALL_MODEL,
            "stream": true,
            "max_tokens": 16,
            "temperature": 0,
            "prompt": "The capital of France is",
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut pending = Vec::new();
    let mut pieces = 0;
    let mut answer = String::new();
    let mut done = false;
    while let Some(chunk) = response.chunk().await.unwrap() {
        pending.extend_from_slice(&chunk);
        while let Some(end) = pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let Some(data) = line.trim_ascii().strip_prefix(b"data: ") else {
                continue;
            };
            if data == b"[DONE]" {
                done = true;
                continue;
            }
            let event: serde_json::Value = serde_json::from_slice(data).unwrap();
            if let Some(content) = event["choices"][0]["text"].as_str() {
                pieces += 1;
                answer.push_str(content);
            }
        }
    }
    assert!(done, "the stream ends with [DONE]");
    assert!(pieces > 1, "the answer arrives in more than one event");
    assert!(!answer.trim().is_empty());

    command(&registry, &platform, LlamaCommand::Stop);
    let stopped = wait_within(&registry, Duration::from_secs(60), |view| {
        view.runtime.transition.is_none()
    })
    .await;
    assert!(matches!(stopped.runtime.process, ProcessState::Stopped));
    assert_eq!(stopped.runtime.failure, None);
}

fn alive(home: &Path) -> bool {
    std::fs::File::open(home.join("life"))
        .is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

async fn stopped_model(registry: &Registry) -> LlamaView {
    let view = wait_for(registry, |view| view.runtime.transition.is_none()).await;
    assert_eq!(view.runtime.process, ProcessState::Stopped);
    assert_eq!(view.runtime.failure, None);
    assert!(!view.runtime.can_stop);
    assert_eq!(view.loaded_model, None);
    assert_eq!(view.starting_model, None);
    view
}

/// The engine and the weights are installed, and nothing runs.
async fn ready_to_start(platform: &Platform) -> Registry {
    let pin = package("b1", "b1").await;
    let mut llama = Llama::with_pin(platform, pin.clone());
    llama.profiles = weights(false, false).await;
    let mut registry = Registry {
        llama: Some(llama),
        ..Registry::default()
    };
    install(&mut registry, platform, pin).await;
    command(
        &registry,
        platform,
        LlamaCommand::Download {
            model: MODEL.into(),
        },
    );
    wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.phase == InstallPhase::Installed)
    })
    .await;
    registry
}

#[tokio::test]
async fn pending_vulkan_row_reports_the_failed_update_and_can_still_run_and_roll_back() {
    use crate::{
        local_models::engines::{Pins, Readings, Slot, rows},
        wire::local_models::{EngineGpu, EngineId, EngineInstall, EnginePlatform, EngineProcess},
    };

    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let mut registry = ready_to_start(&platform).await;
    let row = |registry: &Registry| {
        let view = registry.llama.as_ref().unwrap().snapshot();
        let readings = Readings {
            pins: Pins {
                ollama: false,
                llama: true,
            },
            host: Default::default(),
            llama: Slot::llama(&view),
            ollama: Slot::empty(),
            vllm: Slot::empty(),
            strata: Slot::empty(),
        };
        let row = rows(EnginePlatform::LinuxX86_64, &readings)
            .into_iter()
            .find(|row| row.engine == EngineId::LlamaServer)
            .unwrap();
        assert_eq!(row.gpu, EngineGpu::VerificationPending);
        assert_eq!(row.refusal, None);
        row
    };
    assert_eq!(row(&registry).install, EngineInstall::Staged);
    let start = || LlamaCommand::Start {
        model: MODEL.into(),
    };
    let activate = || LlamaCommand::Activate {
        model: MODEL.into(),
    };
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    assert_eq!(row(&registry).process, EngineProcess::Running);
    command(&registry, &platform, LlamaCommand::Stop);
    stopped_model(&registry).await;
    install(&mut registry, &platform, package("b2", "b2").await).await;
    command(&registry, &platform, activate());
    wait_for(&registry, |view| running(view, "b2")).await;
    command(
        &registry,
        &platform,
        LlamaCommand::Rollback {
            model: MODEL.into(),
        },
    );
    wait_for(&registry, |view| running(view, "b1")).await;
    command(&registry, &platform, LlamaCommand::Stop);
    stopped_model(&registry).await;
    install(&mut registry, &platform, package("b3", "wrong").await).await;
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    command(&registry, &platform, activate());
    wait_for(&registry, |view| {
        view.runtime.failure == Some(Failure::Readiness)
    })
    .await;
    let failed = row(&registry);
    assert_eq!(failed.failure, Some(Failure::Readiness.into()));
    assert_eq!(failed.version.as_deref(), Some("b1"));
    assert_eq!(failed.process, EngineProcess::Running);
    command(&registry, &platform, LlamaCommand::Stop);
    stopped_model(&registry).await;
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    assert_eq!(row(&registry).failure, None);
    command(&registry, &platform, LlamaCommand::Stop);
    stopped_model(&registry).await;
}

#[tokio::test]
async fn stop_ends_a_hanging_start_a_switch_and_its_way_back() {
    if Store::qualification() == Qualification::Unqualified {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let mut registry = ready_to_start(&platform).await;
    let home = registry.llama.as_ref().unwrap().home.clone();
    let start = || LlamaCommand::Start {
        model: MODEL.into(),
    };
    let activate = || LlamaCommand::Activate {
        model: MODEL.into(),
    };
    let hanging = |view: &LlamaView| view.runtime.can_stop && alive(&home);

    let hang = home.join("hang-b1");
    std::fs::write(&hang, []).unwrap();
    command(&registry, &platform, start());
    let view = wait_for(&registry, hanging).await;
    assert_eq!(view.starting_model.as_deref(), Some(MODEL));
    command(&registry, &platform, LlamaCommand::Stop);
    command(&registry, &platform, LlamaCommand::Stop);
    stopped_model(&registry).await;
    assert!(!alive(&home));
    std::fs::remove_file(&hang).unwrap();
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    command(&registry, &platform, LlamaCommand::Stop);
    stopped_model(&registry).await;

    // A switch: the model that ran before is not started again.
    install(&mut registry, &platform, package("b2", "b2").await).await;
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    std::fs::write(home.join("hang-b2"), []).unwrap();
    command(&registry, &platform, activate());
    wait_for(&registry, hanging).await;
    command(&registry, &platform, LlamaCommand::Stop);
    let view = stopped_model(&registry).await;
    assert!(!alive(&home));
    assert_eq!(view.runtime.installed_version.as_deref(), Some("b1"));
    assert_eq!(view.runtime.staged_version.as_deref(), Some("b2"));

    // The way back of a switch that failed.
    install(&mut registry, &platform, package("b3", "wrong").await).await;
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    std::fs::write(&hang, []).unwrap();
    command(&registry, &platform, activate());
    wait_for(&registry, hanging).await;
    command(&registry, &platform, LlamaCommand::Stop);
    let view = stopped_model(&registry).await;
    assert!(!alive(&home));
    assert_eq!(view.runtime.installed_version.as_deref(), Some("b1"));
    std::fs::remove_file(&hang).unwrap();
    command(&registry, &platform, start());
    wait_for(&registry, |view| running(view, "b1")).await;
    command(&registry, &platform, LlamaCommand::Stop);
    stopped_model(&registry).await;
}

#[tokio::test]
async fn stop_pressed_after_the_model_has_answered_still_stops_it() {
    if Store::qualification() == Qualification::Unqualified {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let registry = ready_to_start(&platform).await;
    let home = registry.llama.as_ref().unwrap().home.clone();
    let hold = home.join("hold-report");
    std::fs::write(&hold, []).unwrap();
    command(
        &registry,
        &platform,
        LlamaCommand::Start {
            model: MODEL.into(),
        },
    );
    wait_for(&registry, |_| home.join("report-asked").exists()).await;
    command(&registry, &platform, LlamaCommand::Stop);
    std::fs::remove_file(hold).unwrap();
    let view = stopped_model(&registry).await;
    assert_eq!(view.runtime.installed_version.as_deref(), Some("b1"));
}
