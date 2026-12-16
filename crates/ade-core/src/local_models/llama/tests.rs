use std::io::{BufRead, BufReader, Read, Write};

use ade_platform::{HostOs, PlatformConfig, host_os};
use flate2::{Compression, write::GzEncoder};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt},
    net::TcpListener as AsyncListener,
};

use super::*;
use crate::{local_models::Registry, runtime_packages::InstallPhase, wire::local_models::Action};

const MODEL: &str = "Fixture model";
const FIRST: &str = "fixture-00001-of-00002.gguf";
const SECOND: &str = "fixture-00002-of-00002.gguf";

#[test]
#[ignore = "launched as the supervised llama-server fixture"]
fn serve_fixture() {
    let args: Vec<String> = std::env::var("LLAMA_FIXTURE_ARGS")
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let values = |flag: &str| {
        let index = args.iter().position(|arg| arg == flag).unwrap();
        args[index + 1].as_str()
    };
    assert_eq!(values("--host"), "127.0.0.1");
    assert_eq!(values("--alias"), MODEL);
    assert_eq!(values("--ctx-size"), "4096");
    assert!(args.iter().any(|arg| arg == "--no-webui"));
    let model_path = Path::new(values("--model"));
    assert!(model_path.ends_with(FIRST));
    assert_eq!(std::fs::read(model_path).unwrap(), b"fixture first");
    assert_eq!(
        std::fs::read(model_path.with_file_name(SECOND)).unwrap(),
        b"fixture second"
    );
    assert!(Path::new("fixture/libmodel.so").is_file());

    let build = std::env::var("LLAMA_FIXTURE_BUILD").unwrap();
    let auth = format!("Bearer {}", std::env::var("LLAMA_API_KEY").unwrap());
    let listener = TcpListener::bind((
        Ipv4Addr::LOCALHOST,
        values("--port").parse::<u16>().unwrap(),
    ))
    .unwrap();
    listener.set_nonblocking(true).unwrap();
    let crash = PathBuf::from(std::env::var_os("HOME").unwrap()).join("crash");
    while !crash.exists() {
        match listener.accept() {
            Ok((socket, _)) => {
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut stream = BufReader::new(socket);
                let mut first = String::new();
                if stream.read_line(&mut first).unwrap_or(0) == 0 {
                    continue;
                }
                let mut authenticated = false;
                let mut content_length = 0;
                loop {
                    let mut header = String::new();
                    if stream.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':') {
                        if name.eq_ignore_ascii_case("authorization") {
                            authenticated = value.trim() == auth;
                        }
                        if name.eq_ignore_ascii_case("content-length") {
                            content_length = value.trim().parse::<u64>().unwrap();
                        }
                    }
                }
                std::io::copy(
                    &mut stream.by_ref().take(content_length),
                    &mut std::io::sink(),
                )
                .unwrap();
                let (status, body) = match (authenticated, first.split_ascii_whitespace().nth(1)) {
                    (true, Some("/props")) => (
                        "200 OK",
                        json!({
                            "build_info": format!("{build}-fixture"),
                            "model_alias": MODEL,
                            "model_path": model_path,
                        }),
                    ),
                    (true, Some("/v1/chat/completions")) => (
                        "200 OK",
                        json!({
                            "choices": [{"message": {"content": "fixture reply"}}],
                        }),
                    ),
                    _ => ("401 Unauthorized", json!({})),
                };
                let body = body.to_string();
                let _ = write!(
                    stream.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    let bin = std::env::current_exe().unwrap();
    let bin = bin.to_str().unwrap().replace('\'', "'\\''");
    let test = concat!(module_path!(), "::serve_fixture").trim_start_matches("ade_core::");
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
    let archive = archive.into_inner().unwrap().finish().unwrap();
    PackagePin {
        runtime: LLAMA_SLOT.into(),
        version: version.into(),
        os: HostOs::Linux,
        arch: std::env::consts::ARCH.into(),
        sha256: Sha256::digest(&archive).into(),
        download_bytes: archive.len() as u64,
        url: download_url("fixture.tar.gz", archive, false).await,
        unpacked_limit: 64 * 1024,
        executable: "fixture/llama-server".into(),
    }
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

async fn wait_for(registry: &Registry, expected: impl Fn(&LlamaView) -> bool) -> LlamaView {
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let view = registry.view().llama.unwrap();
            if expected(&view) {
                return view;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("llama-server fixture reached expected state")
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
async fn install_start_try_stop_restart_after_crash_and_rollback() {
    if host_os() != HostOs::Linux {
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
    wait_for(&registry, |view| running(view, "b1")).await;

    command(
        &registry,
        &platform,
        LlamaCommand::Try {
            prompt: "Test prompt".into(),
        },
    );
    let reply = wait_for(&registry, |view| {
        view.job
            .as_ref()
            .is_some_and(|job| job.state == JobState::Succeeded)
    })
    .await;
    assert_eq!(reply.job.unwrap().reply, "fixture reply");

    let crash = registry.llama.as_ref().unwrap().home.join("crash");
    std::fs::write(&crash, []).unwrap();
    wait_for(&registry, |view| {
        matches!(view.runtime.process, ProcessState::Crashed { .. })
    })
    .await;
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
async fn cancel_or_bad_shard_never_publishes_partial_weights() {
    if host_os() != HostOs::Linux {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let mut llama = Llama::with_pin(&platform, package("b1", "b1").await);
    llama.profiles = weights(true, false).await;
    let mut registry = Registry {
        llama: Some(llama),
        ..Registry::default()
    };
    let download = || LlamaCommand::Download {
        model: MODEL.into(),
    };
    command(&registry, &platform, download());
    wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.downloaded_bytes == b"fixture first".len() as u64 + 1)
    })
    .await;
    command(&registry, &platform, LlamaCommand::CancelDownload);
    let cancelled = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.phase == InstallPhase::Cancelled)
    })
    .await;
    assert!(!cancelled.models[0].installed);

    registry.llama.as_mut().unwrap().profiles = weights(false, true).await;
    command(&registry, &platform, download());
    let failed = wait_for(&registry, |view| {
        view.download
            .as_ref()
            .is_some_and(|job| job.progress.failure == Some(Failure::DigestMismatch))
    })
    .await;
    assert!(!failed.models[0].installed);
}
