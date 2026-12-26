//! Provisioning against a local fake server and fake archives with known hashes. Nothing here
//! reaches nodejs.org or the npm registry.

use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

use ade_platform::{HostOs, fake::test_paths};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha512};
use tempfile::TempDir;

use super::{
    Failure, NODE_VERSION, Package, Pins, RuntimeError, Sources, Step,
    archive::{Links, Rule, extract_tgz, sha256_hex},
    ensure_in, find_in, node_dir,
    pins::{CLOSURE, NODE_MODULES_DIGEST, NodePin, closure_from_bun_lock, node_pin, parse_closure},
    rulesync_dir,
};
use crate::homes::{
    StdFs,
    rulesync::{self, PINNED_INTEGRITY, lock_pins_package},
};

// ---------------------------------------------------------------- archives

fn tgz(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(*mode);
        header.set_entry_type(tar::EntryType::Regular);
        builder.append_data(&mut header, path, *data).unwrap();
    }
    finish(builder)
}

fn finish(builder: tar::Builder<Vec<u8>>) -> Vec<u8> {
    let tar_bytes = builder.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&tar_bytes).unwrap();
    encoder.finish().unwrap()
}

fn integrity(bytes: &[u8]) -> String {
    format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes)))
}

/// The digest `rulesync::package_digest` gives a folder with these files.
fn tree_digest(files: &[(&str, &[u8])]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .map(|(path, data)| format!("{path}\0{}\n", sha256_hex(data)))
        .collect();
    lines.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    sha256_hex(lines.concat().as_bytes())
}

// ---------------------------------------------------------------- the fake world

const RULESYNC_JSON: &[u8] =
    br#"{"name":"rulesync","version":"46.0.0","license":"MIT","bin":{"rulesync":"dist/cli/index.js"}}"#;
const RULESYNC_ENTRY: &[u8] = b"#!/usr/bin/env node\nconsole.log('fake rulesync');\n";

struct World {
    /// Path on the server to body.
    routes: HashMap<String, Vec<u8>>,
    pins: Pins,
}

fn package(
    install_path: &str,
    name: &str,
    version: &str,
    body: &[u8],
) -> (Package, String, Vec<u8>) {
    let tarball = tgz(&[
        ("package/package.json", body, 0o644),
        ("package/index.js", b"module.exports = 1;\n", 0o644),
    ]);
    let package = Package {
        install_path: install_path.to_owned(),
        name: name.to_owned(),
        version: version.to_owned(),
        integrity: integrity(&tarball),
    };
    let route = format!("/registry/{}", package.tarball_path());
    (package, route, tarball)
}

fn world() -> World {
    let node_archive = tgz(&[
        (
            "node-v0.0.0-linux-x64/LICENSE",
            b"fake node licence\n",
            0o644,
        ),
        (
            "node-v0.0.0-linux-x64/bin/node",
            b"fake node binary\n",
            0o755,
        ),
        (
            "node-v0.0.0-linux-x64/include/node/node.h",
            b"header\n",
            0o644,
        ),
        (
            "node-v0.0.0-linux-x64/lib/node_modules/npm/bin/npm-cli.js",
            b"npm\n",
            0o644,
        ),
    ]);
    let archive = "node-v0.0.0-linux-x64.tar.gz".to_owned();
    let node = NodePin {
        version: "0.0.0".to_owned(),
        archive: archive.clone(),
        archive_sha256: sha256_hex(&node_archive),
        binary_sha256: sha256_hex(b"fake node binary\n"),
    };
    let mut routes = HashMap::new();
    routes.insert(format!("/dist/v0.0.0/{archive}"), node_archive);

    let rulesync_tarball = tgz(&[
        ("package/package.json", RULESYNC_JSON, 0o644),
        ("package/dist/cli/index.js", RULESYNC_ENTRY, 0o755),
    ]);
    let mut packages = vec![Package {
        install_path: "rulesync".to_owned(),
        name: "rulesync".to_owned(),
        version: "46.0.0".to_owned(),
        integrity: integrity(&rulesync_tarball),
    }];
    routes.insert(
        format!("/registry/{}", packages[0].tarball_path()),
        rulesync_tarball,
    );
    for (install_path, name, version) in [
        ("dep-a", "dep-a", "1.0.0"),
        ("@sc/dep-b", "@sc/dep-b", "2.1.0"),
        ("dep-a/dep-c", "dep-c", "0.3.0"),
        ("alias-x", "dep-x", "4.0.0"),
    ] {
        let (package, route, tarball) = package(install_path, name, version, b"{}");
        routes.insert(route, tarball);
        packages.push(package);
    }
    // Every file the install writes, at its place below `node_modules`.
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("rulesync/package.json".to_owned(), RULESYNC_JSON.to_vec()),
        (
            "rulesync/dist/cli/index.js".to_owned(),
            RULESYNC_ENTRY.to_vec(),
        ),
    ];
    for package in &packages[1..] {
        let place = package.folders().join("/node_modules/");
        files.push((format!("{place}/package.json"), b"{}".to_vec()));
        files.push((
            format!("{place}/index.js"),
            b"module.exports = 1;\n".to_vec(),
        ));
    }
    let listed: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(path, data)| (path.as_str(), data.as_slice()))
        .collect();
    World {
        routes,
        pins: Pins {
            node_modules_digest: tree_digest(&listed),
            node,
            packages,
            tree_digest: tree_digest(&[
                ("package.json", RULESYNC_JSON),
                ("dist/cli/index.js", RULESYNC_ENTRY),
            ]),
        },
    }
}

// ---------------------------------------------------------------- the fake server

struct Server {
    origin: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    address: std::net::SocketAddr,
}

impl Server {
    fn start(routes: HashMap<String, Vec<u8>>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let routes = Arc::new(routes);
        let thread = {
            let (requests, stop) = (requests.clone(), stop.clone());
            thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let (routes, requests) = (routes.clone(), requests.clone());
                    thread::spawn(move || serve(stream, &routes, &requests));
                }
            })
        };
        Server {
            origin: format!("http://{address}"),
            requests,
            stop,
            thread: Some(thread),
            address,
        }
    }

    fn sources(&self) -> Sources {
        Sources::loopback(&self.origin)
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut stream: TcpStream, routes: &HashMap<String, Vec<u8>>, requests: &Mutex<Vec<String>>) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    let line = String::from_utf8_lossy(&head);
    let path = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    requests.lock().unwrap().push(path.clone());
    let (status, body) = match routes.get(&path) {
        Some(body) => ("200 OK", body.as_slice()),
        None => ("404 Not Found", b"missing".as_slice()),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(body);
}

// ---------------------------------------------------------------- the machine

struct Machine {
    _dir: TempDir,
    data: PathBuf,
    fs: StdFs,
}

fn machine() -> Machine {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let paths = test_paths(&root, "prov1").unwrap();
    let data = paths.dirs().data.clone();
    fs::create_dir_all(&data).unwrap();
    Machine {
        fs: StdFs::new(paths),
        data,
        _dir: dir,
    }
}

/// The names below `dir`, or none when it does not exist.
fn names(dir: &Path) -> Vec<String> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = read
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn expect_failure(result: Result<crate::homes::rulesync::Runtime, RuntimeError>) -> RuntimeError {
    result.expect_err("provisioning must fail")
}

// ---------------------------------------------------------------- acceptance

#[tokio::test]
async fn the_fake_server_provisions_a_runtime_that_verifies() {
    let world = world();
    let server = Server::start(world.routes.clone());
    let machine = machine();

    let runtime = ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    runtime.verify(&machine.fs).unwrap();

    assert_eq!(
        runtime.node,
        node_dir(&machine.data, "0.0.0").join("bin").join("node")
    );
    assert_eq!(fs::read(&runtime.node).unwrap(), b"fake node binary\n");
    assert_eq!(
        runtime.package_dir,
        rulesync_dir(&machine.data)
            .join("node_modules")
            .join("rulesync")
    );
    // Only what ADE keeps of Node, the licence included.
    assert_eq!(names(&node_dir(&machine.data, "0.0.0")), ["LICENSE", "bin"]);
    // Nested and scoped packages sit where Node looks for them.
    let modules = rulesync_dir(&machine.data).join("node_modules");
    assert!(
        modules
            .join("dep-a/node_modules/dep-c/package.json")
            .is_file()
    );
    assert!(modules.join("@sc/dep-b/index.js").is_file());
    assert!(modules.join("alias-x/package.json").is_file());
    // No staging folder is left.
    assert_eq!(names(&machine.data.join("runtime").join("node")), ["0.0.0"]);
    assert_eq!(
        names(&machine.data.join("runtime").join("rulesync")),
        ["46.0.0"]
    );
}

#[tokio::test]
async fn a_second_call_reuses_the_install_and_downloads_nothing() {
    let world = world();
    let server = Server::start(world.routes.clone());
    let machine = machine();

    ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    let first = server.request_count();
    assert_eq!(first, 1 + world.pins.packages.len());

    let again = ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    again.verify(&machine.fs).unwrap();
    assert_eq!(server.request_count(), first);
    // The finder alone answers without any server.
    find_in(&machine.data, &machine.fs, &world.pins)
        .unwrap()
        .verify(&machine.fs)
        .unwrap();
}

#[tokio::test]
async fn the_runtime_is_never_the_node_of_the_user() {
    // The only Node the finder can return is the one below ADE's data folder: no PATH lookup
    // exists to be fooled.
    let world = world();
    let server = Server::start(world.routes.clone());
    let machine = machine();
    let runtime = ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    assert!(
        runtime
            .node
            .starts_with(machine.data.join("runtime").join("node"))
    );

    // A Node the owner has elsewhere does not make an empty data folder look provisioned.
    let empty = machine_without_install();
    let error = find_in(&empty.data, &empty.fs, &world.pins).unwrap_err();
    assert_eq!(
        (error.step, error.failure),
        (Step::Node, Failure::NotProvisioned)
    );
}

fn machine_without_install() -> Machine {
    machine()
}

#[tokio::test]
async fn a_fresh_machine_is_not_provisioned_and_names_the_step() {
    let world = world();
    let machine = machine();
    let error = find_in(&machine.data, &machine.fs, &world.pins).unwrap_err();
    assert_eq!(error.step, Step::Node);
    assert_eq!(error.failure, Failure::NotProvisioned);
}

#[tokio::test]
async fn a_tampered_node_archive_fails_and_installs_nothing() {
    let mut world = world();
    let route = format!("/dist/v0.0.0/{}", world.pins.node.archive);
    let mut bytes = world.routes[&route].clone();
    let last = bytes.len() / 2;
    bytes[last] ^= 0xff;
    world.routes.insert(route, bytes);
    let server = Server::start(world.routes.clone());
    let machine = machine();

    let error =
        expect_failure(ensure_in(&machine.data, &machine.fs, &world.pins, server.sources()).await);
    assert_eq!(
        (error.step, error.failure),
        (Step::Node, Failure::DigestMismatch)
    );
    assert!(names(&machine.data.join("runtime").join("node")).is_empty());
    assert!(names(&machine.data.join("runtime").join("rulesync")).is_empty());
}

#[tokio::test]
async fn a_node_archive_with_another_binary_fails_and_installs_nothing() {
    // The archive is the pinned one, but the pin of the binary inside it differs.
    let mut world = world();
    world.pins.node.binary_sha256 = sha256_hex(b"another binary");
    let server = Server::start(world.routes.clone());
    let machine = machine();

    let error =
        expect_failure(ensure_in(&machine.data, &machine.fs, &world.pins, server.sources()).await);
    assert_eq!(
        (error.step, error.failure),
        (Step::Node, Failure::DigestMismatch)
    );
    assert!(names(&machine.data.join("runtime").join("node")).is_empty());
}

#[tokio::test]
async fn a_tampered_rulesync_tarball_fails_and_installs_nothing() {
    for victim in 0..5 {
        let mut world = world();
        let package = world.pins.packages[victim].clone();
        let route = format!("/registry/{}", package.tarball_path());
        let swapped = tgz(&[("package/package.json", b"{\"name\":\"evil\"}", 0o644)]);
        world.routes.insert(route, swapped);
        let server = Server::start(world.routes.clone());
        let machine = machine();

        let error = expect_failure(
            ensure_in(&machine.data, &machine.fs, &world.pins, server.sources()).await,
        );
        assert_eq!(
            (error.step, error.failure),
            (Step::Rulesync, Failure::DigestMismatch),
            "package {}",
            package.name
        );
        // Node is complete and stays; Rulesync left nothing, not even a staging folder.
        assert_eq!(names(&machine.data.join("runtime").join("node")), ["0.0.0"]);
        assert!(names(&machine.data.join("runtime").join("rulesync")).is_empty());
    }
}

#[tokio::test]
async fn a_tree_that_differs_from_the_digest_fails_and_installs_nothing() {
    let mut world = world();
    world.pins.tree_digest = sha256_hex(b"some other tree");
    let server = Server::start(world.routes.clone());
    let machine = machine();

    let error =
        expect_failure(ensure_in(&machine.data, &machine.fs, &world.pins, server.sources()).await);
    assert_eq!(
        (error.step, error.failure),
        (Step::Rulesync, Failure::DigestMismatch)
    );
    assert!(names(&machine.data.join("runtime").join("rulesync")).is_empty());
}

#[tokio::test]
async fn a_package_that_claims_another_version_is_refused() {
    // The tarball has the pinned bytes, yet `package.json` names another version: `verify` says no.
    let mut world = world();
    let wrong = tgz(&[
        (
            "package/package.json",
            br#"{"name":"rulesync","version":"9.9.9","license":"MIT"}"#,
            0o644,
        ),
        ("package/dist/cli/index.js", RULESYNC_ENTRY, 0o755),
    ]);
    world.pins.packages[0].integrity = integrity(&wrong);
    world.routes.insert(
        format!("/registry/{}", world.pins.packages[0].tarball_path()),
        wrong,
    );
    let server = Server::start(world.routes.clone());
    let machine = machine();
    let error =
        expect_failure(ensure_in(&machine.data, &machine.fs, &world.pins, server.sources()).await);
    assert_eq!(error.failure, Failure::DigestMismatch);
    assert!(names(&machine.data.join("runtime").join("rulesync")).is_empty());
}

#[tokio::test]
async fn without_a_network_provisioning_says_so_and_writes_nothing() {
    let world = world();
    // A port nothing listens on.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let machine = machine();
    let error = expect_failure(
        ensure_in(
            &machine.data,
            &machine.fs,
            &world.pins,
            Sources::loopback(&closed),
        )
        .await,
    );
    assert_eq!(
        (error.step, error.failure),
        (Step::Node, Failure::DownloadFailed)
    );
    assert!(error.detail.contains("network"), "{error}");
    assert!(!machine.data.join("runtime").exists());
}

#[tokio::test]
async fn a_missing_file_on_the_server_is_a_download_failure() {
    let mut world = world();
    let route = format!("/registry/{}", world.pins.packages[2].tarball_path());
    world.routes.remove(&route);
    let server = Server::start(world.routes.clone());
    let machine = machine();
    let error =
        expect_failure(ensure_in(&machine.data, &machine.fs, &world.pins, server.sources()).await);
    assert_eq!(
        (error.step, error.failure),
        (Step::Rulesync, Failure::DownloadFailed)
    );
    assert!(names(&machine.data.join("runtime").join("rulesync")).is_empty());
}

#[tokio::test]
async fn an_installed_node_that_was_changed_is_found_damaged_and_replaced() {
    let world = world();
    let server = Server::start(world.routes.clone());
    let machine = machine();
    let runtime = ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    fs::write(&runtime.node, b"swapped for something else").unwrap();

    let error = find_in(&machine.data, &machine.fs, &world.pins).unwrap_err();
    assert_eq!(
        (error.step, error.failure),
        (Step::Node, Failure::DigestMismatch)
    );

    let repaired = ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    assert_eq!(fs::read(&repaired.node).unwrap(), b"fake node binary\n");
    assert_eq!(names(&machine.data.join("runtime").join("node")), ["0.0.0"]);
}

#[tokio::test]
async fn a_changed_rulesync_file_is_found_damaged_and_replaced() {
    let world = world();
    let server = Server::start(world.routes.clone());
    let machine = machine();
    let runtime = ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    fs::write(
        runtime.package_dir.join("dist/cli/index.js"),
        b"process.exit(1)",
    )
    .unwrap();

    let error = find_in(&machine.data, &machine.fs, &world.pins).unwrap_err();
    assert_eq!(
        (error.step, error.failure),
        (Step::Rulesync, Failure::DigestMismatch)
    );

    ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap()
        .verify(&machine.fs)
        .unwrap();
}

#[tokio::test]
async fn a_changed_dependency_file_is_found_damaged_and_replaced() {
    let world = world();
    let server = Server::start(world.routes.clone());
    let machine = machine();
    ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    let modules = rulesync_dir(&machine.data).join("node_modules");
    // The manifest stays; the file Node loads is changed.
    let victim = modules.join("dep-a/node_modules/dep-c/index.js");
    fs::write(&victim, b"process.exit(1)").unwrap();

    let error = find_in(&machine.data, &machine.fs, &world.pins).unwrap_err();
    assert_eq!(
        (error.step, error.failure),
        (Step::Rulesync, Failure::DigestMismatch)
    );

    let before = server.request_count();
    ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    assert!(
        server.request_count() > before,
        "the repair downloads again"
    );
    assert_eq!(fs::read(&victim).unwrap(), b"module.exports = 1;\n");
    find_in(&machine.data, &machine.fs, &world.pins).unwrap();
    assert_eq!(
        names(&machine.data.join("runtime").join("rulesync")),
        ["46.0.0"]
    );
}

#[tokio::test]
async fn a_missing_or_added_dependency_file_is_found_damaged_and_replaced() {
    let world = world();
    let server = Server::start(world.routes.clone());
    let machine = machine();
    ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    let modules = rulesync_dir(&machine.data).join("node_modules");

    // A file gone, its package.json still there.
    let missing = modules.join("@sc/dep-b/index.js");
    fs::remove_file(&missing).unwrap();
    assert!(modules.join("@sc/dep-b/package.json").is_file());
    let error = find_in(&machine.data, &machine.fs, &world.pins).unwrap_err();
    assert_eq!(
        (error.step, error.failure),
        (Step::Rulesync, Failure::DigestMismatch)
    );
    ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    assert!(missing.is_file());

    // A file that no pinned package has.
    fs::write(modules.join("dep-a/injected.js"), b"evil()").unwrap();
    let error = find_in(&machine.data, &machine.fs, &world.pins).unwrap_err();
    assert_eq!(
        (error.step, error.failure),
        (Step::Rulesync, Failure::DigestMismatch)
    );
    ensure_in(&machine.data, &machine.fs, &world.pins, server.sources())
        .await
        .unwrap();
    assert!(!modules.join("dep-a/injected.js").exists());
}

#[tokio::test]
async fn a_whole_tree_digest_that_differs_fails_and_installs_nothing() {
    let mut world = world();
    world.pins.node_modules_digest = sha256_hex(b"some other node_modules");
    let server = Server::start(world.routes.clone());
    let machine = machine();

    let error =
        expect_failure(ensure_in(&machine.data, &machine.fs, &world.pins, server.sources()).await);
    assert_eq!(
        (error.step, error.failure),
        (Step::Rulesync, Failure::DigestMismatch)
    );
    assert!(names(&machine.data.join("runtime").join("rulesync")).is_empty());
}

// ---------------------------------------------------------------- the reader

fn rule(links: Links) -> Rule<'static> {
    Rule {
        strip_first: true,
        only: None,
        links,
        file_limit: 1024,
        total_limit: 4096,
        stream_limit: 1 << 20,
    }
}

#[test]
fn a_path_that_leaves_the_folder_is_refused() {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(1);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::Regular);
    let name = b"package/../../escape.txt";
    header.as_old_mut().name[..name.len()].copy_from_slice(name);
    header.set_cksum();
    builder.append(&header, &b"x"[..]).unwrap();
    let archive = finish(builder);

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let error = extract_tgz(&archive, &dest, &rule(Links::Refuse)).unwrap_err();
    assert_eq!(error.0, "a path leaves the archive's folder");
    assert!(!dir.path().join("escape.txt").exists());
}

#[test]
fn links_are_skipped_for_node_and_refused_for_packages() {
    let mut builder = tar::Builder::new(Vec::new());
    let mut file = tar::Header::new_gnu();
    file.set_size(3);
    file.set_mode(0o644);
    builder
        .append_data(&mut file, "top/a.txt", &b"abc"[..])
        .unwrap();
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    link.set_mode(0o777);
    builder
        .append_link(&mut link, "top/link", "/etc/passwd")
        .unwrap();
    let archive = finish(builder);

    let dir = tempfile::tempdir().unwrap();
    let skipped = dir.path().join("skip");
    fs::create_dir(&skipped).unwrap();
    let written = extract_tgz(&archive, &skipped, &rule(Links::Skip)).unwrap();
    assert_eq!(written, [PathBuf::from("a.txt")]);
    assert!(fs::symlink_metadata(skipped.join("link")).is_err());

    let refused = dir.path().join("refuse");
    fs::create_dir(&refused).unwrap();
    assert_eq!(
        extract_tgz(&archive, &refused, &rule(Links::Refuse))
            .unwrap_err()
            .0,
        "the archive holds a link"
    );
}

#[test]
fn a_file_over_the_limit_and_a_twice_named_path_are_refused() {
    let big = tgz(&[("top/big", &[7u8; 2048], 0o644)]);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("a");
    fs::create_dir(&dest).unwrap();
    assert!(extract_tgz(&big, &dest, &rule(Links::Refuse)).is_err());

    let twice = tgz(&[("top/x", b"1", 0o644), ("top/x", b"2", 0o644)]);
    let dest = dir.path().join("b");
    fs::create_dir(&dest).unwrap();
    assert_eq!(
        extract_tgz(&twice, &dest, &rule(Links::Refuse))
            .unwrap_err()
            .0,
        "an entry names a path twice"
    );
}

#[test]
fn bytes_that_are_not_a_tar_gz_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert!(extract_tgz(b"not an archive", dir.path(), &rule(Links::Refuse)).is_err());
}

// ---------------------------------------------------------------- the pins

#[test]
fn the_built_in_package_list_is_what_bun_lock_resolves_for_rulesync() {
    let lock = include_bytes!("../../../../../bun.lock");
    let derived = closure_from_bun_lock(lock).expect("bun.lock resolves rulesync's closure");
    assert_eq!(
        CLOSURE, derived,
        "crates/ade-core/runtime/rulesync-46.0.0.lock is out of date; it must read:\n{derived}"
    );
}

#[test]
fn the_pinned_package_list_holds_rulesync_with_the_pinned_integrity() {
    let packages = parse_closure(CLOSURE).unwrap();
    let rulesync_package = packages
        .iter()
        .find(|package| package.install_path == "rulesync")
        .unwrap();
    assert_eq!(rulesync_package.name, "rulesync");
    assert_eq!(rulesync_package.version, rulesync::PINNED_VERSION);
    assert_eq!(rulesync_package.integrity, PINNED_INTEGRITY);
    assert!(
        packages
            .iter()
            .all(|package| package.integrity.starts_with("sha512-"))
    );
    // `bun.lock` pins the same integrity.
    let lock = include_str!("../../../../../bun.lock");
    assert!(lock_pins_package(lock));
    // The aliased `js-yaml` of Rulesync is installed under the alias, from the real package.
    let alias = packages
        .iter()
        .find(|package| package.install_path == "js-yaml-v4")
        .unwrap();
    assert_eq!(alias.name, "js-yaml");
    assert_eq!(
        alias.tarball_path(),
        format!("js-yaml/-/js-yaml-{}.tgz", alias.version)
    );
    // A scoped name keeps its scope in the folder and drops it in the file name.
    let scoped = packages
        .iter()
        .find(|package| package.name == "@octokit/types")
        .unwrap();
    assert!(scoped.tarball_path().starts_with("@octokit/types/-/types-"));
}

#[test]
fn the_node_pins_name_the_release_and_hold_sha256_values() {
    let pin = node_pin(HostOs::Linux, "x86_64").unwrap();
    assert_eq!(pin.version, NODE_VERSION);
    assert_eq!(
        pin.archive,
        format!("node-v{NODE_VERSION}-linux-x64.tar.gz")
    );
    for (os, arch) in [
        (HostOs::Linux, "x86_64"),
        (HostOs::Macos, "x86_64"),
        (HostOs::Macos, "aarch64"),
    ] {
        let pin = node_pin(os, arch).unwrap();
        for digest in [&pin.archive_sha256, &pin.binary_sha256] {
            assert_eq!(digest.len(), 64);
            assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
    }
    for (arch, archive, archive_digest, binary_digest) in [
        (
            "x86_64",
            "node-v24.24.0-win-x64.zip",
            "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc",
            "48d1892809ac34d21aed7b21b3fbf6d6a4273b34a6637215e02f2d8fcefcb38e",
        ),
        (
            "aarch64",
            "node-v24.24.0-win-arm64.zip",
            "e182bd1026a6811c5ef22d8380dcc0bbb78006f752ee911f830f9b418e0da22f",
            "d195496fd982b3eb399836039a4e94a110c887aa500d33ac3e4c0a4f347de096",
        ),
    ] {
        let pin = node_pin(HostOs::Windows, arch).unwrap();
        assert_eq!(pin.archive, archive, "{arch}");
        assert_eq!(pin.archive_sha256, archive_digest, "{arch}");
        assert_eq!(pin.binary_sha256, binary_digest, "{arch}");
    }
    assert_eq!(NODE_MODULES_DIGEST.len(), 64);
    assert!(
        NODE_MODULES_DIGEST
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    );
}

#[test]
fn the_package_folders_of_a_nested_scoped_path() {
    let package = Package {
        install_path: "@a/b/@c/d".to_owned(),
        name: "@c/d".to_owned(),
        version: "1.0.0".to_owned(),
        integrity: String::new(),
    };
    assert_eq!(package.folders(), ["@a/b", "@c/d"]);
}

/// The one test that reaches nodejs.org and the npm registry. It runs only where a job asks for
/// ignored tests and has network: `cargo test -p ade-core real_upstream -- --ignored`.
#[tokio::test]
#[ignore = "downloads from nodejs.org and the npm registry"]
async fn real_upstream_provisioning_matches_the_pins_and_runs() {
    let machine = machine();
    let pins = Pins::pinned().unwrap();
    let runtime = ensure_in(&machine.data, &machine.fs, &pins, Sources::upstream())
        .await
        .unwrap();
    runtime.verify(&machine.fs).unwrap();
    find_in(&machine.data, &machine.fs, &pins).unwrap();
    let output = std::process::Command::new(&runtime.node)
        .arg(runtime.package_dir.join(rulesync::ENTRY))
        .arg("--version")
        .env_clear()
        .env("HOME", &machine.data)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        rulesync::PINNED_VERSION
    );
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "downloads both Windows ZIPs from nodejs.org"]
async fn windows_node_zip_matches_published_exe_and_x64_runs() {
    use std::time::Duration;

    use ade_platform::{LaunchSpec, PlatformConfig};

    use super::{archive::file_sha256, fetch::Fetcher, find_node, install_node};
    use crate::accounts::probe::capture_vendor_output;

    assert_eq!(std::env::consts::ARCH, "x86_64");
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(root_path.clone()),
        instance_suffix: Some("node905".into()),
        ..PlatformConfig::default()
    })
    .unwrap();
    let fetcher = Fetcher::new(Sources::upstream()).unwrap();
    let mut pins = Pins::pinned().unwrap();
    for (arch, published_exe_sha256) in [
        (
            "x86_64",
            "48d1892809ac34d21aed7b21b3fbf6d6a4273b34a6637215e02f2d8fcefcb38e",
        ),
        (
            "aarch64",
            "d195496fd982b3eb399836039a4e94a110c887aa500d33ac3e4c0a4f347de096",
        ),
    ] {
        pins.node = node_pin(HostOs::Windows, arch).unwrap();
        let data = root_path.join(arch);
        assert!(!node_dir(&data, NODE_VERSION).exists());
        println!(
            "Downloading and installing {} through adehq",
            pins.node.archive
        );
        let installed = install_node(&data, &pins, &fetcher)
            .await
            .unwrap_or_else(|error| panic!("{}: {error}", pins.node.archive));
        let dir = node_dir(&data, NODE_VERSION);
        assert_eq!(installed, dir.join("node.exe"));
        assert!(dir.join("LICENSE").is_file());
        assert_eq!(find_node(&data, &pins).unwrap(), installed);
        let digest = file_sha256(&installed).unwrap();
        assert_eq!(digest, published_exe_sha256, "{arch}");
        println!("{arch} ZIP node.exe SHA-256 {digest} matches the published digest");
        if arch == "x86_64" {
            let spec = LaunchSpec {
                program: installed,
                args: vec!["--version".into()],
                cwd: root_path.clone(),
                env: rulesync::environment(&root_path),
                tag: "probe:ade-905".into(),
                sandbox: None,
            };
            let (code, output) =
                capture_vendor_output(&platform, &spec, Duration::from_secs(15), 4096)
                    .expect("the installed node.exe starts via adehq");
            assert_eq!(code, Some(0));
            let version = std::str::from_utf8(&output).unwrap().trim();
            println!("x86_64 node.exe --version: {version}");
            assert_eq!(version, format!("v{NODE_VERSION}"));
        }
    }
    println!("aarch64 executable digest checked on x86_64; execution requires Windows arm64");
}
