use std::{ffi::OsString, io::Write, path::Path, time::Duration};

use ade_platform::{Environment, ExitStatus, Platform, PlatformConfig};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    runtime::Handle,
    task::JoinHandle,
};

use super::*;

const RUNTIME: &str = "fixture";
const WAIT: Duration = Duration::from_secs(10);
const EXECUTABLE: &str = "bin/runtime";
const SCRIPT: &[u8] = b"#!/bin/sh\nprintf '%s' '$VERSION' > \"$3\"\nwhile [ ! -f \"$1\" ]; do /bin/sleep 0.02; done\nexit \"$2\"\n";

pub(crate) fn linux_platform(root: &Path) -> Option<Platform> {
    if Store::qualification() != Qualification::Linux {
        ade_platform::fixture_fs::left_out(
            "the runtime package fixture uses Linux pins and shell executables",
        );
        return None;
    }
    Some(native_platform(root))
}

/// The real platform layer on the systems where npm packages are qualified: Linux and macOS
/// (adapters.md 13.6).
pub(crate) fn npm_platform(root: &Path) -> Option<Platform> {
    matches!(
        Store::qualification(),
        Qualification::Linux | Qualification::Macos
    )
    .then(|| native_platform(root))
}

fn native_platform(root: &Path) -> Platform {
    ade_platform::native(PlatformConfig {
        root_override: Some(root.to_owned()),
        instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].to_owned()),
        ..Default::default()
    })
    .unwrap()
}

fn bundle(version: &str) -> Vec<u8> {
    bundle_for(Path::new(EXECUTABLE), version)
}

fn bundle_for(executable: &Path, version: &str) -> Vec<u8> {
    let script = String::from_utf8(SCRIPT.to_vec())
        .unwrap()
        .replace("$VERSION", version);
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(gzip);
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o755);
    header.set_size(script.len() as u64);
    builder
        .append_data(&mut header, executable, script.as_bytes())
        .unwrap();
    let mut gzip = builder.into_inner().unwrap();
    gzip.flush().unwrap();
    gzip.finish().unwrap()
}

enum Body {
    Full,
    Truncated,
    Stall,
    Unavailable,
}

async fn fixture(bytes: Vec<u8>, body: Body) -> (url::Url, JoinHandle<()>) {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/bundle", server.local_addr().unwrap())
        .parse()
        .unwrap();
    let worker = tokio::spawn(async move {
        tokio::time::timeout(WAIT, async {
            let (socket, _) = server.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(socket.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            if matches!(body, Body::Unavailable) {
                socket
                    .get_mut()
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                return;
            }
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            socket.get_mut().write_all(header.as_bytes()).await.unwrap();
            let count = match body {
                Body::Full => bytes.len(),
                _ => bytes.len() / 2,
            };
            socket.get_mut().write_all(&bytes[..count]).await.unwrap();
            if matches!(body, Body::Stall) {
                // Cancellation closes the response before a complete body exists.
                assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
            }
        })
        .await
        .unwrap();
    });
    (url, worker)
}

fn pin(version: &str, url: url::Url, bundle: &[u8]) -> PackagePin {
    PackagePin {
        runtime: RUNTIME.into(),
        version: version.into(),
        os: HostOs::Linux,
        arch: std::env::consts::ARCH.into(),
        url,
        sha256: Sha256::digest(bundle).into(),
        download_bytes: bundle.len() as u64,
        unpacked_limit: 64 * 1024,
        executable: EXECUTABLE.into(),
    }
}

async fn wait_for<T>(mut observe: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(WAIT, async {
        loop {
            if let Some(result) = observe() {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture state deadline")
}

async fn complete(job: &InstallJob) -> InstallProgress {
    wait_for(|| {
        let progress = job.progress();
        matches!(
            progress.phase,
            InstallPhase::Installed | InstallPhase::Cancelled | InstallPhase::Failed
        )
        .then_some(progress)
    })
    .await
}

async fn failed_download_log(
    version: &str,
    served: Vec<u8>,
    body: Body,
    expected_bytes: usize,
    query: Option<&str>,
) -> Vec<String> {
    use std::sync::{Mutex, Once};
    use tracing_subscriber::fmt::MakeWriter;

    // Install runs on a blocking worker. Filter the shared capture by each fixture's version.
    static START: Once = Once::new();
    static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    START.call_once(|| {
        let subscriber = crate::log::subscriber(tracing::level_filters::LevelFilter::WARN, || {
            LOG.make_writer()
        });
        tracing::subscriber::set_global_default(subscriber).unwrap();
    });

    let root = tempfile::tempdir().unwrap();
    let store = Store::new(&native_platform(root.path()));
    let (mut url, worker) = fixture(served, body).await;
    url.set_query(query);
    let pin = PackagePin {
        os: host_os(),
        ..pin(version, url, &vec![0; expected_bytes])
    };
    let job = store.install(&Handle::current(), pin).unwrap();
    assert_eq!(complete(&job).await.failure, Some(Failure::Download));
    worker.await.unwrap();

    let log = LOG.lock().unwrap();
    let archive = format!("archive=\"{RUNTIME} {version}\"");
    String::from_utf8_lossy(&log)
        .lines()
        .filter(|line| line.contains(&archive))
        .map(str::to_owned)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn download_log_reports_http_status() {
    let lines = failed_download_log("http-status", vec![], Body::Unavailable, 32, None).await;
    assert!(
        matches!(lines.as_slice(), [line] if line.ends_with("host=\"127.0.0.1\" cause=HTTP 503")),
        "expected one HTTP 503 download log, got {lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn download_log_reports_interrupted_body() {
    let lines =
        failed_download_log("interrupted-body", vec![0; 32], Body::Truncated, 32, None).await;
    assert!(
        matches!(lines.as_slice(), [line] if line.ends_with("cause=transfer broke off after 16 of 32 bytes")),
        "expected one interrupted body download log, got {lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn download_log_reports_wrong_announced_size() {
    let lines = failed_download_log("announced-size", vec![0; 16], Body::Full, 32, None).await;
    assert!(
        matches!(lines.as_slice(), [line] if line.ends_with("cause=announced size 16 instead of 32 bytes")),
        "expected one announced size download log, got {lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn download_log_omits_url_query() {
    let lines = failed_download_log(
        "query-omitted",
        vec![],
        Body::Unavailable,
        32,
        Some("signature=fixture-query-value"),
    )
    .await;
    assert!(
        matches!(lines.as_slice(), [line] if line.contains("managed package download failed")
            && !line.contains("signature") && !line.contains("fixture-query-value")
            && !line.contains("/bundle")),
        "expected one download log without URL path or query, got {lines:?}"
    );
}

async fn install_fixture(store: &Store, version: &str) {
    let bundle = bundle(version);
    let (url, worker) = fixture(bundle.clone(), Body::Full).await;
    let job = store
        .install(&Handle::current(), pin(version, url, &bundle))
        .unwrap();
    let progress = complete(&job).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    assert_eq!(progress.downloaded_bytes, bundle.len() as u64);
    worker.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_digest_cannot_publish_and_interrupted_staging_is_cleaned() {
    let root = tempfile::tempdir().unwrap();
    let Some(platform) = linux_platform(root.path()) else {
        return;
    };
    let store = Store::new(&platform);
    install_fixture(&store, "1").await;
    let before = store.inventory(RUNTIME).unwrap();
    let bytes = bundle("2");
    let staging = store.directory(RUNTIME).unwrap().join("stage");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join("bundle.tar.gz"), b"leftover bytes").unwrap();

    for (body, expected) in [
        (Body::Truncated, Failure::Download),
        (Body::Full, Failure::DigestMismatch),
    ] {
        // The complete body has the right length but is invalid gzip. A digest
        // failure proves the downloader rejected it before unpacking.
        let served = if matches!(body, Body::Full) {
            vec![0; bytes.len()]
        } else {
            bytes.clone()
        };
        let (url, worker) = fixture(served, body).await;
        let job = store
            .install(&Handle::current(), pin("2", url, &bytes))
            .unwrap();
        assert_eq!(complete(&job).await.failure, Some(expected));
        worker.await.unwrap();
        assert!(!staging.exists());
        assert_eq!(store.inventory(RUNTIME).unwrap(), before);
    }
    install_fixture(&store, "2").await;
    assert_eq!(
        store.inventory(RUNTIME).unwrap().staged.unwrap().version,
        "2"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_partial_transfer_cleans_up_and_releases_the_install_slot() {
    let root = tempfile::tempdir().unwrap();
    let Some(platform) = linux_platform(root.path()) else {
        return;
    };
    let store = Store::new(&platform);
    let bytes = bundle("1");
    let (url, worker) = fixture(bytes.clone(), Body::Stall).await;
    let pin = pin("1", url, &bytes);
    let job = store.install(&Handle::current(), pin.clone()).unwrap();

    let received = wait_for(|| {
        let progress = job.progress();
        (progress.downloaded_bytes > 0).then_some(progress.downloaded_bytes)
    })
    .await;
    assert!(received < bytes.len() as u64);
    assert!(matches!(
        store.install(&Handle::current(), pin),
        Err(Failure::Busy)
    ));
    assert!(job.cancel());
    assert_eq!(complete(&job).await.phase, InstallPhase::Cancelled);
    worker.await.unwrap();
    assert!(!store.directory(RUNTIME).unwrap().join("stage").exists());
    assert_eq!(store.inventory(RUNTIME).unwrap(), Inventory::default());
    install_fixture(&store, "1").await;
}

fn args(trigger: &Path, ready: &Path) -> Vec<OsString> {
    vec![
        trigger.as_os_str().into(),
        "23".into(),
        ready.as_os_str().into(),
    ]
}

async fn readiness(path: &Path, expected: String) -> Result<(), Failure> {
    wait_for(|| {
        fs::read_to_string(path)
            .is_ok_and(|contents| contents == expected)
            .then_some(())
    })
    .await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn promotes_ready_children_restarts_reports_crash_and_rolls_back() {
    let root = tempfile::tempdir().unwrap();
    let Some(platform) = linux_platform(root.path()) else {
        return;
    };
    let store = Store::new(&platform);
    let mut supervisor = Supervisor::new(&platform, RUNTIME.into());
    let trigger = root.path().join("exit");
    let ready = root.path().join("ready");

    install_fixture(&store, "1").await;
    supervisor
        .start(
            StartPackage::Staged,
            args(&trigger, &ready),
            Environment::new(),
            |package| readiness(&ready, package.version),
        )
        .await
        .unwrap();
    assert_eq!(
        supervisor.status(),
        ProcessState::Running {
            version: "1".into()
        }
    );
    assert_eq!(store.rollback(RUNTIME), Err(Failure::Busy));
    remove_file(&ready).unwrap();
    supervisor
        .restart(args(&trigger, &ready), Environment::new(), |package| {
            readiness(&ready, package.version)
        })
        .await
        .unwrap();
    supervisor.stop().unwrap();
    assert_eq!(supervisor.status(), ProcessState::Stopped);
    remove_file(&ready).unwrap();

    install_fixture(&store, "2").await;
    let before = store.inventory(RUNTIME).unwrap();
    assert_eq!(
        supervisor
            .start(
                StartPackage::Staged,
                args(&trigger, &ready),
                Environment::new(),
                |_| async { Err(Failure::Readiness) }
            )
            .await,
        Err(Failure::Readiness)
    );
    assert_eq!(store.inventory(RUNTIME).unwrap(), before);
    remove_file(&ready).unwrap();
    supervisor
        .start(
            StartPackage::Staged,
            args(&trigger, &ready),
            Environment::new(),
            |package| readiness(&ready, package.version),
        )
        .await
        .unwrap();
    fs::write(&trigger, b"").unwrap();
    let crashed = wait_for(|| {
        let state = supervisor.status();
        matches!(state, ProcessState::Crashed { .. }).then_some(state)
    })
    .await;
    assert_eq!(
        crashed,
        ProcessState::Crashed {
            version: "2".into(),
            exit: ExitStatus::UnixCode { code: 23 }
        }
    );
    supervisor.stop().unwrap();

    // A fresh store reads both versions from disk and selects the previous one.
    let store = Store::new(&platform);
    let inventory = store.rollback(RUNTIME).unwrap();
    assert_eq!(inventory.active.unwrap().version, "1");
    assert_eq!(inventory.previous.unwrap().version, "2");
    remove_file(&trigger).unwrap();
    remove_file(&ready).unwrap();
    supervisor
        .start(
            StartPackage::Active,
            args(&trigger, &ready),
            Environment::new(),
            |package| {
                assert_eq!(package.version, "1");
                readiness(&ready, package.version)
            },
        )
        .await
        .unwrap();
    supervisor.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn recovers_a_recorded_child_or_allows_a_confirmed_session_reset() {
    let root = tempfile::tempdir().unwrap();
    let Some(platform) = linux_platform(root.path()) else {
        return;
    };
    let store = Store::new(&platform);
    install_fixture(&store, "1").await;
    let child = platform
        .processes
        .spawn_piped(
            &ade_platform::LaunchSpec {
                program: "/bin/sleep".into(),
                args: vec!["30".into()],
                cwd: root.path().to_owned(),
                env: Environment::new(),
                tag: format!("runtime-{}", Uuid::now_v7()),
                sandbox: None,
            },
            ade_platform::PipedStdio {
                stdin: false,
                stdout: false,
                stderr: false,
            },
        )
        .unwrap();
    let tree = child.tree.record().unwrap();
    let session = matches!(tree.containment, ade_platform::Containment::Session { .. });
    // Simulate the journal left by a core crash. Keep the fixture handle solely
    // to verify exit and to clean up if the test fails before recovery.
    store
        .lock(RUNTIME)
        .unwrap()
        .save(
            "process.json",
            &serde_json::json!({"state": "recorded", "tree": tree}),
        )
        .unwrap();

    let restarted_platform = linux_platform(root.path()).expect("platform remains Linux");
    let mut supervisor = Supervisor::new(&restarted_platform, RUNTIME.into());
    assert_eq!(
        supervisor.reset_recovery(|| panic!("confirmation must not override a live process")),
        Err(Failure::RecoveryRequired)
    );
    let trigger = root.path().join("exit");
    let ready = root.path().join("ready");
    let result = supervisor
        .start(
            StartPackage::Staged,
            args(&trigger, &ready),
            Environment::new(),
            |package| readiness(&ready, package.version),
        )
        .await;
    assert!(matches!(
        child.tree.wait(WAIT).unwrap(),
        Some(ExitStatus::UnixSignal { signal: 9, .. })
    ));

    if session {
        assert_eq!(result, Err(Failure::RecoveryRequired));
        assert_eq!(
            supervisor.reset_recovery(|| false),
            Err(Failure::RecoveryRequired)
        );
        supervisor.reset_recovery(|| true).unwrap();
        supervisor
            .start(
                StartPackage::Staged,
                args(&trigger, &ready),
                Environment::new(),
                |package| readiness(&ready, package.version),
            )
            .await
            .unwrap();
    } else {
        result.unwrap();
    }
    assert_eq!(
        supervisor.status(),
        ProcessState::Running {
            version: "1".into()
        }
    );
    supervisor.stop().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn same_boot_start_marker_requires_confirmation_and_reset_opens_the_slot() {
    let root = tempfile::tempdir().unwrap();
    let Some(platform) = linux_platform(root.path()) else {
        return;
    };
    let store = Store::new(&platform);
    store
        .lock(RUNTIME)
        .unwrap()
        .save(
            "process.json",
            &serde_json::json!({"state": "starting", "boot": platform.processes.boot_id().as_str()}),
        )
        .unwrap();
    let mut supervisor = Supervisor::new(&platform, RUNTIME.into());
    let start = |_: Package| std::future::ready(Err(Failure::Readiness));
    assert_eq!(
        supervisor
            .start(StartPackage::Active, Vec::new(), Environment::new(), start)
            .await,
        Err(Failure::RecoveryRequired)
    );
    assert_eq!(
        supervisor.reset_recovery(|| false),
        Err(Failure::RecoveryRequired)
    );
    supervisor.reset_recovery(|| true).unwrap();
    assert_eq!(
        supervisor
            .start(StartPackage::Active, Vec::new(), Environment::new(), start)
            .await,
        Err(Failure::PackageMissing)
    );
}

#[test]
fn releasing_the_slot_unlocks_even_when_a_duplicate_descriptor_remains_open() {
    let root = tempfile::tempdir().unwrap();
    let Some(platform) = linux_platform(root.path()) else {
        return;
    };
    let store = Store::new(&platform);
    let slot = store.lock(RUNTIME).unwrap();
    // A duplicate descriptor shares the open file description, as a forked
    // child does before close-on-exec. Keep it open across the next operation.
    let inherited = slot.lock.try_clone().unwrap();
    assert!(matches!(store.lock(RUNTIME), Err(Failure::Busy)));
    drop(slot);
    let next = store
        .lock(RUNTIME)
        .expect("drop releases the lock explicitly");
    drop(inherited);
    drop(next);
}

const WINDOWS_EXECUTABLE: &str = "bin/runtime.cmd";

/// A stored zip holding one batch file, written field by field as the zip reader's tests do.
fn zip_bundle(version: &str) -> Vec<u8> {
    let name = WINDOWS_EXECUTABLE.as_bytes();
    let data = format!("@echo off\r\necho {version}\r\n").into_bytes();
    let mut crc = flate2::Crc::new();
    crc.update(&data);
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
    out.extend(&data);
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

/// The ordinary install path on Windows (ADE-276): a zip pin downloads, verifies, unpacks through
/// the zip reader, flushes the files and directories, checks the volume's free space and
/// publishes, twice over. The Linux rows above cover the same path there.
#[tokio::test(flavor = "multi_thread")]
async fn windows_installs_a_zip_package_through_the_store() {
    if Store::qualification() != Qualification::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(root.path().to_owned()),
        instance_suffix: Some(Uuid::now_v7().simple().to_string()[16..].to_owned()),
        ..Default::default()
    })
    .unwrap();
    let store = Store::new(&platform);
    let folder = store.directory(RUNTIME).unwrap();
    for version in ["1", "2"] {
        let bundle = zip_bundle(version);
        let (mut url, worker) = fixture(bundle.clone(), Body::Full).await;
        // The fixture serves any path; the name picks the zip reader.
        url.set_path("/bundle.zip");
        let pin = PackagePin {
            os: HostOs::Windows,
            executable: WINDOWS_EXECUTABLE.into(),
            ..pin(version, url, &bundle)
        };
        let job = store.install(&Handle::current(), pin).unwrap();
        let progress = complete(&job).await;
        assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
        assert_eq!(progress.downloaded_bytes, bundle.len() as u64);
        worker.await.unwrap();

        let staged = store.inventory(RUNTIME).unwrap().staged.unwrap();
        assert_eq!(staged.version, version);
        let installed = folder
            .join("packages")
            .join(staged.directory.to_string())
            .join(WINDOWS_EXECUTABLE);
        assert_eq!(
            fs::read(installed).unwrap(),
            format!("@echo off\r\necho {version}\r\n").into_bytes()
        );
        assert!(!folder.join("stage").exists());
    }
}

async fn npm_registry(
    pin: &NpmPackage<'_>,
    bundle: Vec<u8>,
    digest_matches: bool,
) -> (url::Url, JoinHandle<()>) {
    npm_registry_after(pin, bundle, digest_matches, std::future::ready(true)).await
}

/// It answers once `opens` says so, and goes away at `false`.
async fn npm_registry_after(
    pin: &NpmPackage<'_>,
    bundle: Vec<u8>,
    digest_matches: bool,
    opens: impl Future<Output = bool> + Send + 'static,
) -> (url::Url, JoinHandle<()>) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;
    use sha2::Sha512;

    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let registry = url::Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
    let archive = pin.native.rsplit('/').next().unwrap();
    let tarball_path = format!("{}/-/{archive}-{}.tgz", pin.native, pin.version);
    let tarball = registry.join(&tarball_path).unwrap();
    let integrity = STANDARD.encode(if digest_matches {
        Sha512::digest(&bundle).into()
    } else {
        [0u8; 64]
    });
    let dist = json!({"integrity": format!("sha512-{integrity}"), "tarball": tarball.as_str()});
    let replies = [
        (
            format!("/{}/{}", pin.name.replace('/', "%2f"), pin.version),
            json!({"name":pin.name, "version":pin.version, "dist":dist,
                "optionalDependencies":{(pin.native):pin.version}})
            .to_string()
            .into_bytes(),
        ),
        (
            format!("/{}/{}", pin.native.replace('/', "%2f"), pin.version),
            json!({"name":pin.native, "version":pin.version, "dist":dist})
                .to_string()
                .into_bytes(),
        ),
        (format!("/{tarball_path}"), bundle),
    ];
    let task = tokio::spawn(async move {
        if !opens.await {
            return;
        }
        tokio::time::timeout(WAIT, async {
            for (path, bytes) in replies {
                let (socket, _) = server.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(
                    line.split_whitespace().nth(1).unwrap().to_ascii_lowercase(),
                    path.to_ascii_lowercase(),
                );
                loop {
                    line.clear();
                    assert!(socket.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                socket
                    .get_mut()
                    .write_all(headers.as_bytes())
                    .await
                    .unwrap();
                socket.get_mut().write_all(&bytes).await.unwrap();
            }
        })
        .await
        .unwrap();
    });
    (registry, task)
}

/// A registry that has this package and answers for one download of it.
pub(crate) async fn serve_npm_fixture(pin: &NpmPackage<'_>) -> url::Url {
    let bundle = bundle_for(pin.executable, pin.version);
    npm_registry(pin, bundle, true).await.0
}

/// The same, once the case sends. It goes away if the case drops the sender.
pub(crate) async fn serve_npm_fixture_after(
    pin: &NpmPackage<'_>,
    opens: tokio::sync::oneshot::Receiver<()>,
) -> url::Url {
    let bundle = bundle_for(pin.executable, pin.version);
    let opens = async move { opens.await.is_ok() };
    npm_registry_after(pin, bundle, true, opens).await.0
}

pub(crate) async fn install_npm_fixture(platform: &Platform, pin: &NpmPackage<'_>) -> PathBuf {
    let (registry, server) = npm_registry(pin, bundle_for(pin.executable, pin.version), true).await;
    let store = Store::new(platform);
    let path = tokio::task::block_in_place(|| {
        store
            .ensure_npm_from(&Handle::current(), pin, &registry)
            .unwrap()
    });
    server.await.unwrap();
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn npm_installs_only_verified_archives_and_reuses_the_previous_version_offline() {
    let scratch = tempfile::tempdir().unwrap();
    let Some(platform) = npm_platform(scratch.path()) else {
        ade_platform::fixture_fs::left_out(
            "the native npm fixture needs qualification on this host",
        );
        return;
    };
    let store = Store::new(&platform);
    let mut pin = NpmPackage {
        runtime: "npm-fixture",
        name: "@vendor/runtime",
        native: "@vendor/runtime-linux",
        version: "1.2.3",
        executable: Path::new(EXECUTABLE),
    };
    let install = |pin: &NpmPackage<'_>, registry: &url::Url| {
        tokio::task::block_in_place(|| store.ensure_npm_from(&Handle::current(), pin, registry))
    };
    let (registry, server) = npm_registry(&pin, bundle(pin.version), false).await;
    assert_eq!(install(&pin, &registry), Err(Failure::DigestMismatch));
    server.await.unwrap();
    assert_eq!(store.inventory(pin.runtime).unwrap(), Inventory::default());
    assert_eq!(install(&pin, &registry), Err(Failure::Download));

    let (registry, server) = npm_registry(&pin, bundle(pin.version), true).await;
    let first = install(&pin, &registry).unwrap();
    server.await.unwrap();
    assert_eq!(install(&pin, &registry).unwrap(), first);
    pin.version = "1.2.4";
    let (registry, server) = npm_registry(&pin, bundle(pin.version), true).await;
    let next = install(&pin, &registry).unwrap();
    server.await.unwrap();
    assert_ne!(first, next);
    assert!(first.is_file());
    let inventory = store.inventory(pin.runtime).unwrap();
    assert_eq!(inventory.active.unwrap().version, "1.2.4");
    assert_eq!(inventory.previous.unwrap().version, "1.2.3");

    pin.version = "1.2.3";
    assert_eq!(install(&pin, &registry).unwrap(), first);
    assert_eq!(
        store
            .inventory(pin.runtime)
            .unwrap()
            .active
            .unwrap()
            .version,
        "1.2.3"
    );
}
