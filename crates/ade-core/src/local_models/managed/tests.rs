use std::{ffi::OsStr, net::Ipv4Addr};

use ade_platform::PlatformConfig;
use flate2::{Compression, Crc, write::GzEncoder};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

use super::{super::Registry, *};
use crate::wire::{common::ErrorCode, local_models::RuntimeState};

const PORT_REFUSED: &str = "port-refused";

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
    if host_os() == HostOs::Windows {
        assert_eq!(
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap()),
            home
        );
    } else {
        assert_eq!(std::env::var("PATH").as_deref(), Ok("/usr/bin:/bin"));
    }

    let address: std::net::SocketAddrV4 = std::env::var("OLLAMA_HOST").unwrap().parse().unwrap();
    assert_eq!(*address.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(address.port(), 11434);
    let listener = std::net::TcpListener::bind(address).unwrap_or_else(|error| {
        // Nobody reads this process's output, so the reason is left in its home.
        std::fs::write(home.join(PORT_REFUSED), format!("{address}: {error}")).unwrap();
        panic!("{address}: {error}");
    });
    listener.set_nonblocking(true).unwrap();
    let hang = home.join(format!("hang-{version}"));
    if hang.exists() {
        hang_with_a_helper(&home, &hang);
    }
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

/// A start that hangs: the port is taken and nobody answers. The program has a helper process,
/// as Ollama has its runners. Each holds the lock of its own file for as long as it lives.
fn hang_with_a_helper(home: &Path, hang: &Path) {
    const HELPER: &str = "ADE_OLLAMA_FIXTURE_HELPER";
    let wait = || {
        while hang.exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    if std::env::var_os(HELPER).is_some() {
        #[cfg(windows)]
        std::fs::write(home.join("helper-pid"), std::process::id().to_string()).unwrap();
        let life = std::fs::File::create(home.join("helper-life")).unwrap();
        life.lock().unwrap();
        wait();
        return;
    }
    #[cfg(windows)]
    std::fs::write(home.join("program-pid"), std::process::id().to_string()).unwrap();
    let life = std::fs::File::create(home.join("program-life")).unwrap();
    life.lock().unwrap();
    let free = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = free.local_addr().unwrap();
    drop(free);
    let mut helper = std::process::Command::new(std::env::current_exe().unwrap())
        .args(std::env::args_os().skip(1))
        .env(HELPER, "1")
        .env("OLLAMA_HOST", address.to_string())
        .spawn()
        .unwrap();
    wait();
    helper.kill().unwrap();
    helper.wait().unwrap();
}

/// Whether the fixture process that locks this file is alive.
fn alive(life: &Path) -> bool {
    std::fs::File::open(life)
        .is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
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

/// The launcher that runs `serve_fixture`, a POSIX shell script or a Windows batch file.
fn child_script(version: &str) -> String {
    let windows = host_os() == HostOs::Windows;
    if version == "exit-immediately" {
        return if windows {
            "@echo off\r\nexit /b 37\r\n".into()
        } else {
            "#!/bin/sh\nexit 37\n".into()
        };
    }
    let exe = std::env::current_exe().unwrap();
    let exe = exe.to_str().expect("UTF-8 test executable path");
    let test = concat!(module_path!(), "::serve_fixture").trim_start_matches("ade_core::");
    if windows {
        let exe = exe.replace('%', "%%");
        return format!(
            "@echo off\r\nif not \"%~1\"==\"serve\" exit /b 2\r\nif not \"%~2\"==\"\" exit /b 2\r\nset \"ADE_OLLAMA_FIXTURE_VERSION={version}\"\r\n\"{exe}\" --exact \"{test}\" --ignored --nocapture\r\nexit /b %errorlevel%\r\n"
        );
    }
    let exe = exe.replace('\'', "'\\''");
    format!(
        "#!/bin/sh\n[ \"$#\" -eq 1 ] && [ \"$1\" = serve ] || exit 2\nexport ADE_OLLAMA_FIXTURE_VERSION='{version}'\nexec '{exe}' --exact '{test}' --ignored --nocapture\n"
    )
}

/// The fixture in the format of the reviewed archive for this OS: Zstandard tar on Linux, gzip
/// tar with an internal library link on macOS, zip on Windows. Returns the archive, its file
/// name and the launcher's path inside it.
fn fixture_bundle(version: &str) -> (Vec<u8>, &'static str, &'static str) {
    let script = child_script(version);
    if host_os() == HostOs::Windows {
        let launcher = "bin/ollama.cmd";
        let archive = zip_fixture(&[
            (launcher, script.as_bytes()),
            ("lib/ollama/libfixture.so", b"library".as_slice()),
        ]);
        return (archive, "fixture.zip", launcher);
    }
    let mut tar = tar::Builder::new(Vec::new());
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
    let tar = tar.into_inner().unwrap();
    if host_os() == HostOs::Macos {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        std::io::Write::write_all(&mut gzip, &tar).unwrap();
        return (gzip.finish().unwrap(), "fixture.tar.gz", "bin/ollama");
    }
    let archive = ruzstd::encoding::compress_to_vec(
        tar.as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    (archive, "fixture.tar.zst", "bin/ollama")
}

/// A stored zip, written field by field: a local header and data per file, then the central
/// directory and its end record.
fn zip_fixture(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = Vec::new();
    let mut central = Vec::new();
    for (name, bytes) in files {
        let mut crc = Crc::new();
        crc.update(bytes);
        let offset = u32::try_from(zip.len()).unwrap();
        let size = u32::try_from(bytes.len()).unwrap();
        let mut metadata = Vec::new();
        for value in [crc.sum(), size, size] {
            metadata.extend(value.to_le_bytes());
        }
        metadata.extend(u16::try_from(name.len()).unwrap().to_le_bytes());

        zip.extend(0x0403_4b50u32.to_le_bytes());
        zip.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // version, flags, stored, time and date
        zip.extend(&metadata);
        zip.extend(0u16.to_le_bytes()); // extra data length
        zip.extend(name.as_bytes());
        zip.extend(*bytes);

        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend(&metadata);
        central.extend([0u8; 12]); // extra and comment lengths, disk and attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let central_offset = u32::try_from(zip.len()).unwrap();
    let central_size = u32::try_from(central.len()).unwrap();
    let entries = u16::try_from(files.len()).unwrap();
    zip.extend(central);
    zip.extend(0x0605_4b50u32.to_le_bytes());
    zip.extend([0, 0, 0, 0]); // this disk and the central directory's disk
    zip.extend(entries.to_le_bytes());
    zip.extend(entries.to_le_bytes());
    zip.extend(central_size.to_le_bytes());
    zip.extend(central_offset.to_le_bytes());
    zip.extend(0u16.to_le_bytes()); // comment length
    zip
}

async fn package(version: &str, advertised: &str, pause: bool) -> PackagePin {
    let (archive, archive_name, executable) = fixture_bundle(advertised);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let url = format!("http://{}/{archive_name}", listener.local_addr().unwrap());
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
        os: host_os(),
        arch: std::env::consts::ARCH.into(),
        url: url.parse().unwrap(),
        sha256,
        download_bytes,
        unpacked_limit: 64 * 1024,
        executable: executable.into(),
    }
}

/// The fixtures serve their own package in place of the reviewed pin, so they build the
/// managed runtime themselves.
fn supported(platform: &Platform, pin: PackagePin) -> Registry {
    let registry = Registry {
        managed: Some(Managed::with_pin(platform, pin)),
        ..Registry::default()
    };
    registry.lock().runtime = RuntimeState::Unchecked;
    registry
}

/// A wait that runs out names the line that called it, the last view it saw, and why the server
/// could not take its port, if that was so.
#[track_caller]
fn wait_for(
    registry: &Registry,
    observe: impl Fn(&ManagedView) -> bool,
) -> impl Future<Output = ManagedView> {
    let caller = std::panic::Location::caller();
    async move {
        let mut last = None;
        let reached = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let snapshot = registry.view().managed.unwrap();
                if observe(&snapshot) {
                    return snapshot;
                }
                last = Some(snapshot);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        reached.unwrap_or_else(|_| {
            let home = registry.managed.as_ref().unwrap().home();
            let port = std::fs::read_to_string(home.join(PORT_REFUSED));
            panic!(
                "managed fixture did not reach the state expected at {caller} within 12s, last seen: {}, port refused: {}",
                serde_json::to_string(&last).unwrap(),
                port.as_deref().unwrap_or("no")
            )
        })
    }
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
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("1.0", "1.0", false).await;
    let mut registry = supported(&platform, pin.clone());
    install(&mut registry, &platform, pin).await;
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
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("1.0", "exit-immediately", false).await;
    let mut registry = supported(&platform, pin.clone());
    install(&mut registry, &platform, pin).await;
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
    real_install_and_serve(&registry, &platform).await;
}

/// Builds the registry the way core does, with no fixture help, so the hosted macOS and
/// Windows runners show that their reviewed pins reach the page (ADE-23).
#[test]
fn core_offers_the_managed_install_on_linux_macos_and_windows() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = reviewed_pin().expect("reviewed pin for the hosted runner");
    let registry = Registry::new(&platform);
    let view = registry.view();
    assert!(view.state == RuntimeState::Unchecked);
    let managed = view.managed.expect("managed Ollama on this system");
    assert!(managed.can_install);
    assert_eq!(managed.pin_version, VERSION);
    assert_eq!(managed.download_bytes, pin.download_bytes);
    assert!(managed.installed_version.is_none());
    assert!(managed.install.is_none());
}

#[tokio::test]
#[ignore = "downloads the pinned upstream package on a hosted macOS or Windows runner"]
async fn real_pinned_install_and_serve_on_macos_and_windows() {
    assert_ne!(host_os(), HostOs::Linux);
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let registry = supported(&platform, reviewed_pin().expect("reviewed host pin"));
    real_install_and_serve(&registry, &platform).await;
}

/// Installs the reviewed package, starts it, reads its version and empty inventory, stops it.
async fn real_install_and_serve(registry: &Registry, platform: &Platform) {
    let managed = registry.managed.as_ref().expect("reviewed host pin");
    command(registry, platform, Action::InstallManaged);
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
        "archive decode and extraction: {:.3} s",
        elapsed.as_secs_f64()
    );

    command(registry, platform, Action::StartManaged);
    tokio::time::timeout(MODEL_READY_BOUND + Duration::from_secs(30), async {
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
    assert_eq!(version, VERSION);
    assert!(models.is_empty());
    println!("/api/version returned {version}; /api/tags returned an empty inventory");

    command(registry, platform, Action::StopManaged);
    wait_for(registry, |view| {
        view.transition.is_none() && view.process == ProcessState::Stopped
    })
    .await;
    assert!(!registry.view().using_managed);
}

#[tokio::test]
async fn cancels_download_and_refuses_bad_digest_without_publishing() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("1.0", "1.0", true).await;
    let mut registry = supported(&platform, pin);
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

#[test]
fn every_hosted_system_has_a_reviewed_pin_for_its_own_archive() {
    let pin = reviewed_pin().expect("reviewed pin for the hosted runner");
    assert_eq!(pin.os, host_os());
    assert_eq!(pin.arch, std::env::consts::ARCH);
    assert_eq!(pin.version, VERSION);
    assert_eq!(pin.url.scheme(), "https");
    let (suffix, executable) = match host_os() {
        HostOs::Linux => (".tar.zst", "bin/ollama"),
        HostOs::Macos => ("-darwin.tgz", "ollama"),
        HostOs::Windows => (".zip", "ollama.exe"),
    };
    assert!(pin.url.path().ends_with(suffix), "{}", pin.url);
    assert_eq!(pin.executable, Path::new(executable));
    assert!(pin.unpacked_limit > pin.download_bytes);
}

#[test]
fn the_launch_environment_keeps_a_private_home_on_each_system() {
    let home = Path::new("runtime").join("home");
    let models = home.join("models");
    let address = std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, 40_000));
    let env = launch_environment(&home, &models, address);
    let value = |name: &str| env.get(OsStr::new(name));
    assert_eq!(value("HOME"), Some(home.as_os_str()));
    assert_eq!(value("OLLAMA_MODELS"), Some(models.as_os_str()));
    assert_eq!(value("OLLAMA_HOST"), Some(OsStr::new("127.0.0.1:40000")));
    assert_eq!(value("OLLAMA_NO_CLOUD"), Some(OsStr::new("1")));
    if host_os() == HostOs::Windows {
        assert_eq!(value("USERPROFILE"), Some(home.as_os_str()));
        assert!(value("PATH").is_none());
        assert_eq!(
            value("SystemRoot").map(OsStr::to_owned),
            std::env::var_os("SystemRoot")
        );
    } else {
        assert!(value("USERPROFILE").is_none());
        assert_eq!(value("PATH"), Some(OsStr::new("/usr/bin:/bin")));
    }
}

/// Waits until the start hangs with both its processes, and checks that Stop is offered.
async fn wait_for_hang(registry: &Registry) {
    let home = registry.managed.as_ref().unwrap().home();
    let hanging = wait_for(registry, |view| {
        view.can_stop && alive(&home.join("program-life")) && alive(&home.join("helper-life"))
    })
    .await;
    assert!(matches!(hanging.transition, Some(Transition::Starting)));
}

#[cfg(windows)]
struct StopProbeProcess {
    name: &'static str,
    pid: u32,
    start: u64,
    life: PathBuf,
}

#[cfg(windows)]
impl StopProbeProcess {
    fn read(name: &'static str, home: &Path) -> Self {
        let pid = std::fs::read_to_string(home.join(format!("{name}-pid")))
            .unwrap()
            .parse()
            .unwrap();
        let start = ade_platform::process_facts(pid)
            .expect("live fixture identity")
            .start;
        let process = Self {
            name,
            pid,
            start,
            life: home.join(format!("{name}-life")),
        };
        assert!(
            process.runs() && process.lock_blocked().unwrap(),
            "{name} must be alive and holding its lock before Stop"
        );
        process
    }

    fn runs(&self) -> bool {
        ade_platform::process_runs(self.pid, self.start)
    }

    fn lock_blocked(&self) -> std::io::Result<bool> {
        match std::fs::File::open(&self.life)?.try_lock() {
            Ok(()) => Ok(false),
            Err(std::fs::TryLockError::WouldBlock) => Ok(true),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

#[cfg(windows)]
async fn trace_stop(
    registry: &Registry,
    stopped: &ManagedView,
    processes: [StopProbeProcess; 2],
) -> [bool; 2] {
    let first_at = tokio::time::Instant::now();
    let mut first_blocked = [false; 2];
    let mut first_free_ms = [None; 2];
    let mut product_fault = false;
    for tick in 0..=100 {
        let later;
        let view = if tick == 0 {
            stopped
        } else {
            tokio::time::sleep_until(first_at + Duration::from_millis(tick * 10)).await;
            later = registry.view().managed.unwrap();
            &later
        };
        // Check both identities before either lock. Only the numeric identities survive Stop.
        let live = processes.each_ref().map(StopProbeProcess::runs);
        let locks = processes.each_ref().map(StopProbeProcess::lock_blocked);
        let elapsed_ms = first_at.elapsed().as_secs_f64() * 1000.0;
        let [program, helper] = &processes;
        println!(
            "ADE1060 sample={tick} elapsed_ms={elapsed_ms:.3} state={:?} settled={} failure={:?} program={}/{} live={} blocked={:?} helper={}/{} live={} blocked={:?}",
            view.process,
            view.transition.is_none(),
            view.failure,
            program.pid,
            program.start,
            live[0],
            locks[0],
            helper.pid,
            helper.start,
            live[1],
            locks[1],
        );
        if view.process == ProcessState::Stopped
            && view.transition.is_none()
            && live.contains(&true)
        {
            product_fault = true;
            println!("ADE1060 PRODUCT_FAULT sample={tick} identity alive while Stopped");
        }
        for (index, lock) in locks.into_iter().enumerate() {
            let blocked = lock.expect("fixture try_lock must return acquired or WouldBlock");
            if tick == 0 {
                first_blocked[index] = blocked;
            } else if first_blocked[index] && !blocked && first_free_ms[index].is_none() {
                first_free_ms[index] = Some(elapsed_ms);
            }
        }
    }
    assert!(!product_fault, "fixture identity alive while Stopped");
    for (index, process) in processes.iter().enumerate() {
        if first_blocked[index] {
            match first_free_ms[index] {
                Some(ms) => println!("ADE1060 {} first_free_ms={ms:.3}", process.name),
                None => println!(
                    "ADE1060 {} still blocked at the end of sampling",
                    process.name
                ),
            }
        }
    }
    first_blocked
}

/// Stops a hanging start, twice as two devices can, and checks that nothing is left of it.
async fn stop_hanging(registry: &Registry, platform: &Platform) -> ManagedView {
    let home = registry.managed.as_ref().unwrap().home();
    #[cfg(windows)]
    let probe = std::env::var_os("ADE_1060_STOP_PROBE")
        .map(|_| ["program", "helper"].map(|name| StopProbeProcess::read(name, &home)));
    command(registry, platform, Action::StopManaged);
    command(registry, platform, Action::StopManaged);
    let stopped = wait_for(registry, |view| view.transition.is_none()).await;
    #[cfg(windows)]
    let first_locks = match probe {
        Some(processes) => Some(trace_stop(registry, &stopped, processes).await),
        None => None,
    };
    #[cfg(not(windows))]
    let first_locks: Option<[bool; 2]> = None;
    assert_eq!(stopped.process, ProcessState::Stopped);
    assert_eq!(stopped.failure, None);
    assert!(!stopped.can_stop);
    assert!(!registry.view().using_managed);
    let [program, helper] = first_locks
        .unwrap_or_else(|| ["program-life", "helper-life"].map(|name| alive(&home.join(name))));
    if first_locks.is_some() {
        let outcome = if program || helper {
            "blocked"
        } else {
            "clear"
        };
        println!("ADE1060 FIRST_LOOK {outcome}");
    }
    assert!(!program, "ADE1060 program-life was blocked at first look");
    assert!(!helper, "ADE1060 helper-life was blocked at first look");
    stopped
}

async fn wait_for_version(registry: &Registry, expected: &str) {
    wait_for(
        registry,
        |view| matches!(&view.process, ProcessState::Running { version } if version == expected),
    )
    .await;
}

/// Version 1.0 runs and the update, which advertises `advertised`, is staged.
async fn running_with_an_update(platform: &Platform, advertised: &str) -> Registry {
    let pin = package("1.0", "1.0", false).await;
    let mut registry = supported(platform, pin.clone());
    install(&mut registry, platform, pin).await;
    command(&registry, platform, Action::StartManaged);
    wait_for_version(&registry, "1.0").await;
    command(&registry, platform, Action::StopManaged);
    wait_for(&registry, |view| view.transition.is_none()).await;
    let update = package("2.0", advertised, false).await;
    install(&mut registry, platform, update).await;
    command(&registry, platform, Action::StartManaged);
    wait_for_version(&registry, "1.0").await;
    registry
}

#[tokio::test]
async fn stop_ends_a_hanging_start_and_the_same_package_starts_again() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("1.0", "1.0", false).await;
    let mut registry = supported(&platform, pin.clone());
    install(&mut registry, &platform, pin).await;
    let home = registry.managed.as_ref().unwrap().home();
    platform.paths.ensure_private_dir(&home).unwrap();
    let hang = home.join("hang-1.0");
    std::fs::write(&hang, []).unwrap();
    command(&registry, &platform, Action::StartManaged);
    wait_for_hang(&registry).await;
    let stopped = stop_hanging(&registry, &platform).await;
    assert!(stopped.installed_version.is_none());
    assert_eq!(stopped.staged_version.as_deref(), Some("1.0"));

    std::fs::remove_file(hang).unwrap();
    command(&registry, &platform, Action::StartManaged);
    wait_for_version(&registry, "1.0").await;
    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| view.transition.is_none()).await;
}

#[tokio::test]
async fn stop_during_an_update_keeps_the_old_version_selected_and_starts_nothing() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let registry = running_with_an_update(&platform, "2.0").await;
    let home = registry.managed.as_ref().unwrap().home();
    std::fs::write(home.join("hang-2.0"), []).unwrap();
    command(&registry, &platform, Action::ActivateManaged);
    wait_for_hang(&registry).await;
    let stopped = stop_hanging(&registry, &platform).await;
    assert_eq!(stopped.installed_version.as_deref(), Some("1.0"));
    assert_eq!(stopped.staged_version.as_deref(), Some("2.0"));
    assert!(!stopped.staged_failed);

    command(&registry, &platform, Action::StartManaged);
    wait_for_version(&registry, "1.0").await;
    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| view.transition.is_none()).await;
}

#[tokio::test]
async fn stop_during_the_way_back_of_an_update_leaves_the_old_version_whole() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let registry = running_with_an_update(&platform, "wrong").await;
    let home = registry.managed.as_ref().unwrap().home();
    let hang = home.join("hang-1.0");
    std::fs::write(&hang, []).unwrap();
    command(&registry, &platform, Action::ActivateManaged);
    wait_for_hang(&registry).await;
    let stopped = stop_hanging(&registry, &platform).await;
    assert_eq!(stopped.installed_version.as_deref(), Some("1.0"));
    assert_eq!(stopped.staged_version.as_deref(), Some("2.0"));
    assert!(stopped.staged_failed);

    std::fs::remove_file(hang).unwrap();
    command(&registry, &platform, Action::StartManaged);
    wait_for_version(&registry, "1.0").await;
    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| view.transition.is_none()).await;
}

/// An Ollama that the person started: the fixture as a child of this test, which core did not
/// start and has no record of.
struct Outside {
    child: std::process::Child,
    api: Ollama,
    _root: tempfile::TempDir,
}

impl Outside {
    const VERSION: &str = "0.9";

    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let library = root.path().join("lib").join("ollama");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(library.join("libfixture.so"), b"library").unwrap();
        let address = engine_address().unwrap();
        let test = concat!(module_path!(), "::serve_fixture").trim_start_matches("ade_core::");
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--ignored", "--nocapture"])
            .current_dir(root.path())
            .env_clear()
            .envs(launch_environment(&home, &home.join("models"), address).iter())
            .env("ADE_OLLAMA_FIXTURE_VERSION", Self::VERSION)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut outside = Self {
            child,
            api: Ollama::new(format!("http://{address}")),
            _root: root,
        };
        tokio::time::timeout(Duration::from_secs(12), async {
            while outside.api.probe().await.is_err() {
                if let Some(status) = outside.child.try_wait().unwrap() {
                    let port = std::fs::read_to_string(home.join(PORT_REFUSED));
                    panic!("the outside Ollama ended with {status}, port refused: {port:?}");
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the outside Ollama answers");
        outside
    }

    /// The process that this test started still answers on its port and has not ended.
    async fn assert_untouched(&mut self, after: &str) {
        let answer = self.api.probe().await.map(|(version, _)| version);
        assert_eq!(answer.as_deref(), Ok(Self::VERSION), "after {after}");
        let ended = self.child.try_wait().unwrap();
        assert!(ended.is_none(), "ended after {after}: {ended:?}");
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Event: a person has their own Ollama running, connects it, disconnects it, then installs,
/// starts and stops the one of adehq.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outside_ollama_outlives_its_connection_and_the_managed_one() {
    let mut outside = Outside::start().await;
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let pin = package("1.0", "1.0", false).await;
    let mut registry = supported(&platform, pin.clone());
    registry.ollama = outside.api.clone();
    let attach = |registry: &Registry, action| {
        tokio::task::block_in_place(|| command(registry, &platform, action));
    };

    attach(&registry, Action::Connect);
    assert!(registry.view().state == RuntimeState::Connected);
    assert_eq!(registry.view().version.as_deref(), Some(Outside::VERSION));
    outside.assert_untouched("connect").await;
    attach(&registry, Action::Disconnect);
    assert!(registry.view().state == RuntimeState::Available);
    outside.assert_untouched("disconnect").await;

    install(&mut registry, &platform, pin).await;
    outside.assert_untouched("install").await;
    command(&registry, &platform, Action::StartManaged);
    wait_for_version(&registry, "1.0").await;
    assert!(registry.view().using_managed);
    assert_eq!(registry.view().version.as_deref(), Some("1.0"));
    outside.assert_untouched("start").await;
    let refused = registry
        .action(&Handle::current(), &platform.machine_load, &Action::Connect)
        .err()
        .expect("Connect is refused while the managed one runs");
    assert_eq!(refused.code, ErrorCode::Conflict);
    command(&registry, &platform, Action::StopManaged);
    wait_for(&registry, |view| {
        view.transition.is_none() && view.process == ProcessState::Stopped
    })
    .await;
    assert!(!registry.view().using_managed);
    outside.assert_untouched("stop").await;

    attach(&registry, Action::Connect);
    assert!(registry.view().state == RuntimeState::Connected);
    assert_eq!(registry.view().version.as_deref(), Some(Outside::VERSION));
    outside.assert_untouched("connecting again").await;
}
