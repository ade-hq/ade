use ade_platform::PlatformConfig;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

use super::{super::Registry, *};

const CHILD: &str = r#"#!/usr/bin/python3
import json
import os
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

home = Path(os.environ["HOME"])
assert sys.argv[1:] == ["serve"]
assert os.environ["OLLAMA_NO_CLOUD"] == "1"
assert Path(os.environ["OLLAMA_MODELS"]) == home / "models"
assert Path("lib/ollama/libfixture.so").resolve().is_file()

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/api/version":
            data = {"version": "$VERSION"}
        elif self.path == "/api/tags":
            data = {"models": []}
        else:
            self.send_error(404)
            return
        payload = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

host, port = os.environ["OLLAMA_HOST"].split(":")
assert host == "127.0.0.1" and port != "11434"
with HTTPServer((host, int(port)), Handler) as server:
    server.timeout = 0.05
    while not (home / "crash").exists():
        server.handle_request()
sys.exit(37)
"#;

fn fixture_bundle(version: &str) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    let script = CHILD.replace("$VERSION", version);
    for (name, bytes, mode) in [
        ("bin/ollama", script.as_bytes(), 0o755),
        ("lib/ollama/libfixture.so.1", b"library".as_slice(), 0o644),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(mode);
        header.set_size(bytes.len() as u64);
        tar.append_data(&mut header, name, bytes).unwrap();
    }
    let mut link = tar::Header::new_gnu();
    link.set_size(0);
    link.set_entry_type(tar::EntryType::Symlink);
    tar.append_link(&mut link, "lib/ollama/libfixture.so", "libfixture.so.1")
        .unwrap();
    ruzstd::encoding::compress_to_vec(
        tar.into_inner().unwrap().as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    )
}

async fn package(version: &str, advertised: &str, pause: bool) -> PackagePin {
    let archive = fixture_bundle(advertised);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/fixture.tar.zst", listener.local_addr().unwrap());
    let sha256 = Sha256::digest(&archive).into();
    let download_bytes = archive.len() as u64;
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        loop {
            let mut line = String::new();
            assert!(socket.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {download_bytes}\r\nConnection: close\r\n\r\n"
        );
        socket
            .get_mut()
            .write_all(headers.as_bytes())
            .await
            .unwrap();
        if pause {
            socket.get_mut().write_all(&archive[..1]).await.unwrap();
            socket.read_line(&mut String::new()).await.unwrap();
        } else {
            socket.get_mut().write_all(&archive).await.unwrap();
        }
    });
    PackagePin {
        runtime: SLOT.into(),
        version: version.into(),
        os: HostOs::Linux,
        arch: std::env::consts::ARCH.into(),
        url: url.parse().unwrap(),
        sha256,
        download_bytes,
        unpacked_limit: 64 * 1024,
        executable: "bin/ollama".into(),
    }
}

async fn wait_for(registry: &Registry, observe: impl Fn(&ManagedView) -> bool) -> ManagedView {
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let snapshot = registry.view().managed.unwrap();
            if observe(&snapshot) {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("managed fixture reached expected state")
}

fn command(registry: &Registry, platform: &Platform, action: Action) {
    registry
        .action(&Handle::current(), &platform.machine_load, &action)
        .unwrap();
}

fn platform(root: &Path) -> Platform {
    ade_platform::native(PlatformConfig {
        root_override: Some(root.to_owned()),
        instance_suffix: Some(uuid::Uuid::now_v7().simple().to_string()[16..].to_owned()),
        ..Default::default()
    })
    .unwrap()
}

async fn install(registry: &mut Registry, platform: &Platform, pin: PackagePin) {
    registry.managed.as_mut().unwrap().pin = pin;
    command(registry, platform, Action::InstallManaged);
    wait_for(registry, |view| {
        view.install
            .as_ref()
            .is_some_and(|job| job.phase == InstallPhase::Installed)
    })
    .await;
}

#[tokio::test]
async fn install_start_stop_crash_recovery_and_version_checked_rollback() {
    if host_os() != HostOs::Linux {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let mut registry = Registry::new(&platform);
    install(&mut registry, &platform, package("1.0", "1.0", false).await).await;
    assert!(registry.view().managed.unwrap().installed_version.is_none());
    command(&registry, &platform, Action::StartManaged);
    wait_for(&registry, |view| {
        matches!(view.process, ProcessState::Running { .. })
    })
    .await;
    assert!(registry.view().using_managed);
    assert_eq!(registry.view().version.as_deref(), Some("1.0"));

    let marker = registry.managed.as_ref().unwrap().home().join("crash");
    std::fs::write(&marker, b"crash").unwrap();
    wait_for(&registry, |view| {
        matches!(view.process, ProcessState::Crashed { .. })
    })
    .await;
    assert!(!registry.view().using_managed);
    std::fs::remove_file(marker).unwrap();
    command(&registry, &platform, Action::StartManaged);
    wait_for(&registry, |view| {
        matches!(view.process, ProcessState::Running { .. })
    })
    .await;
    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| {
        view.transition.is_none() && view.process == ProcessState::Stopped
    })
    .await;
    assert!(!registry.view().using_managed);

    install(
        &mut registry,
        &platform,
        package("2.0", "wrong", false).await,
    )
    .await;
    command(&registry, &platform, Action::ActivateManaged);
    let failed = wait_for(&registry, |view| view.failure == Some(Failure::Readiness)).await;
    assert_eq!(failed.installed_version.as_deref(), Some("1.0"));
    assert!(!failed.can_rollback);

    install(&mut registry, &platform, package("2.1", "2.1", false).await).await;
    command(&registry, &platform, Action::ActivateManaged);
    wait_for(&registry, |view| {
        view.installed_version.as_deref() == Some("2.1") && view.transition.is_none()
    })
    .await;
    assert_eq!(registry.view().version.as_deref(), Some("2.1"));
    command(&registry, &platform, Action::RollbackManaged);
    wait_for(&registry, |view| {
        view.installed_version.as_deref() == Some("1.0") && view.transition.is_none()
    })
    .await;
    assert_eq!(registry.view().version.as_deref(), Some("1.0"));
    assert!(registry.view().using_managed);
    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| {
        view.transition.is_none() && view.process == ProcessState::Stopped
    })
    .await;
}

#[tokio::test]
async fn cancels_download_and_refuses_bad_digest_without_publishing() {
    if host_os() != HostOs::Linux {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("1.0", "1.0", true).await;
    let mut registry = Registry {
        managed: Some(Managed::with_pin(&platform, pin)),
        ..Registry::default()
    };
    command(&registry, &platform, Action::InstallManaged);
    wait_for(&registry, |view| {
        view.install
            .as_ref()
            .is_some_and(|job| job.phase == InstallPhase::Downloading && job.downloaded_bytes == 1)
    })
    .await;
    command(&registry, &platform, Action::CancelInstall);
    let cancelled = wait_for(&registry, |view| {
        view.install
            .as_ref()
            .is_some_and(|job| job.phase == InstallPhase::Cancelled)
    })
    .await;
    assert!(cancelled.staged_version.is_none());

    let mut pin = package("1.0", "1.0", false).await;
    pin.sha256[0] ^= 1;
    registry.managed.as_mut().unwrap().pin = pin;
    command(&registry, &platform, Action::InstallManaged);
    let failed = wait_for(&registry, |view| {
        view.install
            .as_ref()
            .is_some_and(|job| job.failure == Some(Failure::DigestMismatch))
    })
    .await;
    assert!(failed.staged_version.is_none());
    assert!(failed.installed_version.is_none());
}
