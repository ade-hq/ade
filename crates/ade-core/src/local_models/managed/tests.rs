use ade_platform::PlatformConfig;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

use super::{super::Registry, *};

// The archive's launcher runs this Rust HTTP stand-in in the supervised child.
#[test]
#[ignore = "launched as the supervised Ollama fixture"]
fn serve_fixture() {
    let version = std::env::var("ADE_OLLAMA_FIXTURE_VERSION").expect("fixture version");
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(std::env::var("OLLAMA_NO_CLOUD").as_deref(), Ok("1"));
    assert_eq!(
        PathBuf::from(std::env::var_os("OLLAMA_MODELS").unwrap()),
        home.join("models"),
    );
    assert!(Path::new("lib/ollama/libfixture.so").is_file());

    let address: std::net::SocketAddrV4 = std::env::var("OLLAMA_HOST").unwrap().parse().unwrap();
    assert_eq!(*address.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(address.port(), 11434);
    let listener = std::net::TcpListener::bind(address).unwrap();
    listener.set_nonblocking(true).unwrap();
    let crash = home.join("crash");
    while !crash.exists() {
        match listener.accept() {
            Ok((socket, _)) => fixture_response(socket, &version),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("Ollama fixture accept: {error}"),
        }
    }
    std::process::exit(37);
}

fn fixture_response(socket: std::net::TcpStream, version: &str) {
    use std::io::{BufRead, Write};

    // Windows and macOS sockets inherit the listener's non-blocking mode.
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut socket = std::io::BufReader::new(socket);
    let mut first = String::new();
    if socket.read_line(&mut first).unwrap_or(0) == 0 {
        return;
    }
    loop {
        let mut line = String::new();
        if socket.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
    }
    let body = match first.split_ascii_whitespace().nth(1) {
        Some("/api/version") => serde_json::json!({ "version": version }),
        Some("/api/tags") => serde_json::json!({ "models": [] }),
        _ => panic!("unexpected Ollama fixture request"),
    }
    .to_string();
    write!(
        socket.get_mut(),
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn child_script(version: &str) -> String {
    if version == "exit-immediately" {
        return "#!/bin/sh\nexit 37\n".into();
    }
    let exe = std::env::current_exe().unwrap();
    let exe = exe
        .to_str()
        .expect("UTF-8 test executable path")
        .replace('\'', "'\\''");
    let test = concat!(module_path!(), "::serve_fixture").trim_start_matches("ade_core::");
    format!(
        "#!/bin/sh\n[ \"$#\" -eq 1 ] && [ \"$1\" = serve ] || exit 2\nexport ADE_OLLAMA_FIXTURE_VERSION='{version}'\nexec '{exe}' --exact '{test}' --ignored --nocapture\n"
    )
}

fn fixture_bundle(version: &str) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    let script = child_script(version);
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
    command(&registry, &platform, Action::StartManaged);
    wait_for(&registry, |view| {
        matches!(view.process, ProcessState::Running { .. })
    })
    .await;
    command(&registry, &platform, Action::ActivateManaged);
    let failed = wait_for(&registry, |view| view.failure == Some(Failure::Readiness)).await;
    assert_eq!(failed.installed_version.as_deref(), Some("1.0"));
    assert_eq!(failed.staged_version.as_deref(), Some("2.0"));
    assert!(failed.staged_failed);
    assert!(matches!(failed.process, ProcessState::Running { ref version } if version == "1.0"));
    assert!(registry.view().using_managed);
    assert_eq!(registry.view().version.as_deref(), Some("1.0"));
    assert!(!failed.can_rollback);
    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| {
        view.transition.is_none() && view.process == ProcessState::Stopped
    })
    .await;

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
async fn reports_a_child_exit_before_the_readiness_deadline() {
    if host_os() != HostOs::Linux {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let mut registry = Registry::new(&platform);
    install(
        &mut registry,
        &platform,
        package("1.0", "exit-immediately", false).await,
    )
    .await;
    command(&registry, &platform, Action::StartManaged);
    // wait_for has a shorter deadline than the normal readiness probe.
    let failed = wait_for(&registry, |view| view.failure == Some(Failure::Readiness)).await;
    assert!(matches!(
        failed.process,
        ProcessState::Failed {
            failure: Failure::Readiness
        }
    ));
    assert!(failed.installed_version.is_none());
    assert!(!registry.view().using_managed);
}

#[tokio::test]
#[ignore = "downloads the pinned upstream package on an approved disposable Linux machine"]
async fn real_pinned_install_and_serve() {
    assert_eq!(host_os(), HostOs::Linux);
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let registry = Registry::new(&platform);
    let managed = registry.managed.as_ref().expect("reviewed host pin");
    command(&registry, &platform, Action::InstallManaged);
    tokio::time::timeout(Duration::from_secs(40 * 60), async {
        loop {
            let snapshot = managed.snapshot();
            assert!(snapshot.failure.is_none(), "{:?}", snapshot.failure);
            let job = snapshot.install.expect("install started");
            assert!(job.failure.is_none(), "{:?}", job.failure);
            if job.phase == InstallPhase::Installed {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .expect("real pinned install finished");
    let elapsed = managed
        .activity
        .lock()
        .expect("managed Ollama activity")
        .install
        .as_ref()
        .and_then(InstallJob::extraction_elapsed)
        .expect("extraction timing");
    println!(
        "ruzstd decode and tar extraction: {:.3} s",
        elapsed.as_secs_f64()
    );

    command(&registry, &platform, Action::StartManaged);
    tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            let snapshot = managed.snapshot();
            assert!(snapshot.failure.is_none(), "{:?}", snapshot.failure);
            if matches!(snapshot.process, ProcessState::Running { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("real Ollama started");
    let api = registry.lock().managed_api.clone().expect("managed client");
    let (version, models) = api.probe().await.expect("Ollama HTTP response");
    assert_eq!(version, "another version");
    assert!(models.is_empty());
    println!("/api/version returned {version}; /api/tags returned an empty inventory");

    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| {
        view.transition.is_none() && view.process == ProcessState::Stopped
    })
    .await;
    assert!(!registry.view().using_managed);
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
