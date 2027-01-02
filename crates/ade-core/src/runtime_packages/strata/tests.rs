use std::{fs, path::Path, process::Stdio, time::Duration};

use ade_platform::{PlatformConfig, native};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
    time::{sleep, timeout},
};

use super::*;
use crate::homes::provision::archive::{Links, Rule, extract_tar_stream};
use crate::runtime_packages::InstallPhase;

const JOB_BOUND: Duration = Duration::from_secs(180);
const BRIDGE_BOUND: Duration = Duration::from_secs(20);

#[test]
fn tar_materializes_an_internal_link_in_an_implicit_directory() {
    let mut archive = tar::Builder::new(Vec::new());
    let contents = b"runtime file";
    let mut file = tar::Header::new_gnu();
    file.set_mode(0o644);
    file.set_size(contents.len() as u64);
    archive
        .append_data(&mut file, "original", contents.as_slice())
        .unwrap();
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    archive
        .append_link(&mut link, "aliases/runtime", "../original")
        .unwrap();

    let archive = archive.into_inner().unwrap();
    let destination = tempfile::tempdir().unwrap();
    extract_tar_stream(
        archive.as_slice(),
        destination.path(),
        &Rule {
            strip_first: false,
            only: None,
            links: Links::WithinArchive,
            file_limit: 8192,
            total_limit: 8192,
            stream_limit: 8192,
        },
    )
    .unwrap();
    let alias = destination.path().join("aliases/runtime");
    assert!(fs::symlink_metadata(&alias).unwrap().is_file());
    assert_eq!(fs::read(alias).unwrap(), contents);
}

fn platform(root: &Path) -> Platform {
    native(PlatformConfig {
        root_override: Some(root.to_owned()),
        instance_suffix: Some("strataproof".into()),
        ..Default::default()
    })
    .expect("native package platform")
}

async fn finish(job: InstallJob) -> Result<(), Failure> {
    let result = timeout(JOB_BOUND, async {
        loop {
            let progress = job.progress();
            match progress.phase {
                InstallPhase::Installed => return Ok(()),
                InstallPhase::Failed => return Err(progress.failure.expect("failure reason")),
                InstallPhase::Cancelled => panic!("unexpected cancellation"),
                _ => sleep(Duration::from_millis(25)).await,
            }
        }
    })
    .await;
    result.unwrap_or_else(|_| {
        job.cancel();
        panic!(
            "runtime package job deadline in phase {:?}",
            job.progress().phase
        );
    })
}

async fn probe_bridge(packages: &StrataPackages, package: &Package, root: &Path) {
    let entry = packages
        .management_entrypoint(package)
        .expect("tuple entrypoint");
    for path in [&entry.program, &entry.cwd, &entry.engine, &entry.state] {
        assert!(path.starts_with(root), "resolved outside the new prefix");
    }
    assert_eq!(
        entry.env.get("HOME".as_ref()),
        Some(entry.state.as_os_str())
    );
    let notices = entry
        .engine
        .parent()
        .expect("engine component directory")
        .join("licenses/strata-static-components.txt");
    assert!(
        fs::read_to_string(notices)
            .expect("bundled engine notices")
            .contains("Zstandard")
    );

    let mut command = Command::new(&entry.program);
    command
        .env_clear()
        .envs(entry.env.iter())
        .current_dir(&entry.cwd)
        .args(&entry.args)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .expect("start the bundled management bridge");
    child
        .stdin
        .take()
        .expect("bridge stdin")
        .write_all(b"{}")
        .await
        .expect("send malformed probe without starting an engine");
    let output = timeout(BRIDGE_BOUND, child.wait_with_output())
        .await
        .expect("bridge deadline")
        .expect("bridge exit");
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("management protocol JSON");
    assert_eq!(response["schema_version"], 1);
    assert_eq!(response["ok"], false);
    assert_eq!(response["exit_code"], 2);
}

async fn serve_bad_archive() -> (url::Url, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind loopback fixture");
    let address = listener.local_addr().expect("fixture address");
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept archive request");
        // Read the entire request before replying so the close delivers all response bytes.
        let mut requests = BufReader::new(&mut socket);
        let mut header = String::new();
        loop {
            header.clear();
            let count = requests.read_line(&mut header).await.expect("HTTP request");
            if count == 0 || header == "\r\n" {
                break;
            }
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad")
            .await
            .expect("bad archive response");
    });
    (
        format!("http://{address}/invalid.tar.gz")
            .parse()
            .expect("fixture URL"),
        handle,
    )
}

#[tokio::test]
#[ignore = "downloads pinned upstream archives on GitHub-hosted runners"]
async fn hosted_strata_packages_stage_select_rollback_and_relocate() {
    crate::log::init();
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    assert_eq!(
        std::env::var("GITHUB_REPOSITORY").as_deref(),
        Ok("ade-hq/ade")
    );
    let scratch = tempfile::tempdir().expect("package scratch directory");
    let first_prefix = scratch.path().join("first prefix");
    let second_prefix = scratch.path().join("moved prefix");
    let runtime = Handle::current();
    let packages = StrataPackages::new(&platform(&first_prefix));
    let profile = Profile::current().expect("required hosted architecture");
    assert_eq!(
        std::env::var("ADE_STRATA_PROFILE").as_deref(),
        Ok(profile.platform)
    );
    println!(
        "Strata {RELEASE} Control {CONTROL_VERSION} and Inkling {ENGINE_VERSION} {} {}",
        profile.platform, profile.backend
    );

    finish(packages.stage(&runtime).expect("stage first pinned tuple"))
        .await
        .expect("stage exact archives");
    let staged = packages.inventory().expect("first inventory");
    let first = staged.staged.expect("first staged tuple");
    assert!(staged.active.is_none());
    probe_bridge(&packages, &first, &first_prefix).await;
    packages.select_staged(&first).expect("select first tuple");

    fs::rename(&first_prefix, &second_prefix).expect("relocate the entire ADE data prefix");
    let packages = StrataPackages::new(&platform(&second_prefix));
    assert_eq!(packages.inventory().unwrap().active.as_ref(), Some(&first));
    probe_bridge(&packages, &first, &second_prefix).await;

    finish(packages.stage(&runtime).expect("stage replacement"))
        .await
        .expect("replacement archive verification");
    let staged = packages.inventory().expect("replacement inventory");
    let second = staged.staged.expect("staged replacement");
    assert_ne!(first, second);
    assert_eq!(staged.active.as_ref(), Some(&first));
    assert!(staged.previous.is_none());
    packages.select_staged(&second).expect("select replacement");
    let committed = packages.inventory().expect("selected tuple inventory");
    assert_eq!(committed.active.as_ref(), Some(&second));
    assert_eq!(committed.previous.as_ref(), Some(&first));
    assert!(committed.staged.is_none());

    let (url, response) = serve_bad_archive().await;
    let mut candidate = profile.archives();
    candidate[1].url = url;
    candidate[1].download_bytes = 3;
    let invalid = packages
        .stage_tuple(&runtime, profile, candidate)
        .expect("inspect invalid candidate");
    assert_eq!(finish(invalid).await, Err(Failure::DigestMismatch));
    response.await.expect("fixture completed");
    assert_eq!(packages.inventory().unwrap(), committed);
    let rolled_back = packages.rollback().expect("restore first tuple as a unit");
    assert_eq!(rolled_back.active.as_ref(), Some(&first));
    assert_eq!(rolled_back.previous.as_ref(), Some(&second));
    assert!(rolled_back.staged.is_none());
    probe_bridge(&packages, &first, &second_prefix).await;
    println!(
        "Verified pinned staging, retained notices, two-prefix bridge launch, digest refusal, and tuple rollback"
    );
}
