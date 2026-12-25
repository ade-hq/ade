//! The install against a small fake list and a loopback origin. The wheels are stored zips and the
//! standalone Python a gzip tar, in the shapes of the pinned files.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_platform::{
    BootId, DiskSpace, MachineCounters, MachineLoadSource, PlatformError, ProcessSample,
    ProcessTicks, RecordedTree, is_runnable_file,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    runtime::Handle,
    task::JoinHandle,
};

use super::*;
use crate::runtime_packages::{InstallProgress, tests::linux_platform};

const WAIT: Duration = Duration::from_secs(120);
const BLOCK: u64 = 4096;
const CHILD_ROOT: &str = "ADE_VLLM_CUT_ROOT";
const CHILD_ORIGIN: &str = "ADE_VLLM_CUT_ORIGIN";

/// One entry of a fake wheel: its name, its bytes and its Unix mode.
type Entry = (String, Vec<u8>, u32);

fn entry(name: &str, body: &[u8]) -> Entry {
    (name.to_owned(), body.to_vec(), 0o100_644)
}

/// A zip with stored entries and Unix modes, as a wheel carries them.
fn zip(entries: &[Entry]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut central = Vec::new();
    let short = |into: &mut Vec<u8>, values: &[u16]| {
        for value in values {
            into.extend_from_slice(&value.to_le_bytes());
        }
    };
    let long = |into: &mut Vec<u8>, values: &[u32]| {
        for value in values {
            into.extend_from_slice(&value.to_le_bytes());
        }
    };
    for (name, body, mode) in entries {
        let offset = data.len() as u32;
        let mut crc = flate2::Crc::new();
        crc.update(body);
        let sizes = [crc.sum(), body.len() as u32, body.len() as u32];
        long(&mut data, &[0x0403_4b50]);
        short(&mut data, &[20, 0, 0, 0, 0]);
        long(&mut data, &sizes);
        short(&mut data, &[name.len() as u16, 0]);
        data.extend_from_slice(name.as_bytes());
        data.extend_from_slice(body);

        long(&mut central, &[0x0201_4b50]);
        short(&mut central, &[(3 << 8) | 20, 20, 0, 0, 0, 0]);
        long(&mut central, &sizes);
        short(&mut central, &[name.len() as u16, 0, 0, 0, 0]);
        long(&mut central, &[mode << 16, offset]);
        central.extend_from_slice(name.as_bytes());
    }
    let (size, offset) = (central.len() as u32, data.len() as u32);
    data.extend_from_slice(&central);
    long(&mut data, &[0x0605_4b50]);
    short(
        &mut data,
        &[0, 0, entries.len() as u16, entries.len() as u16],
    );
    long(&mut data, &[size, offset]);
    short(&mut data, &[0]);
    data
}

/// A standalone Python: a program and the alias that upstream ships as a link to it.
fn python() -> Vec<u8> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(gzip);
    let program = b"#!/bin/sh\n";
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o755);
    header.set_size(program.len() as u64);
    builder
        .append_data(&mut header, "python/bin/python3.12", &program[..])
        .unwrap();
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    builder
        .append_link(&mut header, "python/bin/python3", "python3.12")
        .unwrap();
    builder.into_inner().unwrap().finish().unwrap()
}

/// One file of the fake list: its name, its bytes and the chips it is only for.
#[derive(Clone)]
struct Published {
    name: &'static str,
    bytes: Vec<u8>,
    chips: &'static [&'static str],
}

const PYTHON: &str = "python.tar.gz";
const COMMON: &str = "common-1-py3-none-any.whl";
const ONE: &str = "device_one-1-py3-none-any.whl";
const TWO: &str = "device_two-1-py3-none-any.whl";

/// Python, a wheel for every card with each kind of data folder, and one wheel for each of two
/// chips, which share an empty file as the device wheels do. `many` adds small files to the
/// common wheel, so that unpacking it takes a while.
fn published(many: usize) -> Vec<Published> {
    let mut common = vec![
        entry("common/__init__.py", b"COMMON = 1\n"),
        entry("common-1.data/purelib/pure/module.py", b"PURE = 1\n"),
        entry("common-1.data/data/share/doc.txt", b"a manual\n"),
        (
            "common-1.data/data/bin/tool".into(),
            b"#!/bin/sh\n".to_vec(),
            0o100_755,
        ),
        (
            "common-1.data/scripts/script".into(),
            b"#!python\n".to_vec(),
            0o100_755,
        ),
        entry("common-1.dist-info/METADATA", b"Name: common\n"),
    ];
    common.extend((0..many).map(|index| entry(&format!("many/{index}.py"), b"\n")));
    vec![
        Published {
            name: PYTHON,
            bytes: python(),
            chips: &[],
        },
        Published {
            name: COMMON,
            bytes: zip(&common),
            chips: &[],
        },
        Published {
            name: ONE,
            bytes: zip(&[
                entry("shared/__init__.py", b""),
                entry("shared/one.bin", &[1; 6000]),
            ]),
            chips: &["gfx1100"],
        },
        Published {
            name: TWO,
            bytes: zip(&[
                entry("shared/__init__.py", b""),
                entry("shared/two.bin", &[2; 9000]),
            ]),
            chips: &["gfx1200"],
        },
    ]
}

fn installed_bytes(file: &Published) -> u64 {
    // Room for the files and folders of each fake, in whole blocks.
    64 * BLOCK + 2 * BLOCK * (file.bytes.len() as u64 / 64)
}

/// The list as the lock file writes it, with the files served at `origin`.
fn list(origin: &str, files: &[Published]) -> FileList {
    let digest = |file: &Published| hex::encode(Sha256::digest(&file.bytes));
    let wheels: Vec<_> = files[1..]
        .iter()
        .map(|file| {
            // Our own wheel names where we publish it, the others where upstream does.
            let key = if file.name == COMMON {
                "release_url"
            } else {
                "url"
            };
            let mut wheel = json!({
                "filename": file.name,
                "sha256": digest(file),
                "bytes": file.bytes.len(),
                "installed_bytes": installed_bytes(file),
            });
            wheel[key] = format!("{origin}{}", file.name).into();
            if !file.chips.is_empty() {
                wheel["chips"] = json!(file.chips);
            }
            wheel
        })
        .collect();
    let python = &files[0];
    FileList::parse(
        &json!({
            "inputs": {"python": {
                "filename": python.name,
                "url": format!("{origin}{}", python.name),
                "sha256": digest(python),
            }},
            "standalone_python": {
                "bytes": python.bytes.len(),
                "installed_bytes": installed_bytes(python),
            },
            "wheels": wheels,
        })
        .to_string(),
    )
    .unwrap()
}

/// How the origin answers for one file.
#[derive(Clone, Copy)]
enum Answer {
    /// The whole file, or the rest of it from where a range starts.
    Whole,
    /// Half of what was asked, then the connection ends.
    Cut,
    /// Half of what was asked, then nothing until the client goes away.
    Stall,
    /// The whole file also when a range was asked.
    NoRanges,
    /// Bytes of the right length that are not the file's.
    Wrong,
}

/// A request: the file and where its range started.
type Asked = (String, Option<usize>);

struct Origin {
    url: String,
    answers: Arc<Mutex<HashMap<&'static str, Answer>>>,
    asked: Arc<Mutex<Vec<Asked>>>,
    server: JoinHandle<()>,
}

impl Origin {
    async fn serve(files: &[Published]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let answers: Arc<Mutex<HashMap<&'static str, Answer>>> = Arc::default();
        let asked: Arc<Mutex<Vec<Asked>>> = Arc::default();
        let files: HashMap<_, _> = files
            .iter()
            .map(|file| (file.name.to_owned(), file.bytes.clone()))
            .collect();
        let (behave, record) = (Arc::clone(&answers), Arc::clone(&asked));
        let server = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let (mut name, mut from) = (String::new(), None);
                loop {
                    let mut line = String::new();
                    if socket.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(path) = line.strip_prefix("GET /") {
                        name = path.split(' ').next().unwrap().to_owned();
                    }
                    if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = range.trim().trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                let Some(body) = files.get(&name) else {
                    continue;
                };
                record.lock().unwrap().push((name.clone(), from));
                let answer = behave
                    .lock()
                    .unwrap()
                    .get(name.as_str())
                    .copied()
                    .unwrap_or(Answer::Whole);
                let start = match answer {
                    Answer::NoRanges => None,
                    _ => from,
                };
                let rest = &body[start.unwrap_or(0)..];
                let status = match start {
                    Some(start) => format!(
                        "206 Partial Content\r\nContent-Range: bytes {start}-{}/{}",
                        body.len() - 1,
                        body.len()
                    ),
                    None => "200 OK".into(),
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                let sent = match answer {
                    Answer::Cut | Answer::Stall => rest[..rest.len() / 2].to_vec(),
                    Answer::Wrong => vec![0; rest.len()],
                    Answer::Whole | Answer::NoRanges => rest.to_vec(),
                };
                // A client that was killed or cancelled closes while we write.
                if socket.get_mut().write_all(header.as_bytes()).await.is_err()
                    || socket.get_mut().write_all(&sent).await.is_err()
                {
                    continue;
                }
                let _ = socket.get_mut().flush().await;
                if matches!(answer, Answer::Stall) {
                    let _ = socket.read(&mut [0]).await;
                }
            }
        });
        Self {
            url,
            answers,
            asked,
            server,
        }
    }

    fn answer(&self, file: &'static str, answer: Answer) {
        self.answers.lock().unwrap().insert(file, answer);
    }

    /// The requests since the last call.
    fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn whole(name: &str) -> Asked {
    (name.to_owned(), None)
}

async fn until<T>(mut observe: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(WAIT, async {
        loop {
            if let Some(result) = observe() {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("fixture state deadline")
}

async fn finished(job: &InstallJob) -> InstallProgress {
    until(|| (!job.running()).then(|| job.progress())).await
}

fn start(store: &Store, origin: &Origin, files: &[Published], chips: &[&str]) -> InstallJob {
    let chips: Vec<String> = chips.iter().map(|&chip| chip.to_owned()).collect();
    install(store, &Handle::current(), &list(&origin.url, files), &chips).unwrap()
}

async fn run_to_end(
    store: &Store,
    origin: &Origin,
    files: &[Published],
    chips: &[&str],
) -> InstallProgress {
    finished(&start(store, origin, files, chips)).await
}

fn slot_path(store: &Store) -> PathBuf {
    store.directory(RUNTIME).unwrap()
}

/// The tree of the staged build.
fn build(store: &Store) -> PathBuf {
    let staged = store.inventory(RUNTIME).unwrap().staged.unwrap();
    slot_path(store)
        .join("packages")
        .join(staged.directory.to_string())
}

fn size(files: &[Published], names: &[&str]) -> u64 {
    files
        .iter()
        .filter(|file| names.contains(&file.name))
        .map(|file| file.bytes.len() as u64)
        .sum()
}

/// Nothing is listed, nothing half-unpacked is left and no build folder exists.
fn nothing_installed(store: &Store) {
    assert_eq!(store.inventory(RUNTIME).unwrap(), Inventory::default());
    let slot = slot_path(store);
    assert!(!slot.join("stage").exists());
    assert_eq!(fs::read_dir(slot.join("packages")).unwrap().count(), 0);
}

struct Disk(u64);

impl MachineLoadSource for Disk {
    fn read(&self, _: &Path) -> Result<MachineCounters, PlatformError> {
        Err(PlatformError::Unsupported { what: "fake disk" })
    }

    fn read_processes(
        &self,
        _: &BootId,
        _: &[RecordedTree],
        _: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        Err(PlatformError::Unsupported { what: "fake disk" })
    }

    fn disk_space(&self, _: &Path) -> Result<DiskSpace, PlatformError> {
        Ok(DiskSpace {
            available_bytes: self.0,
            total_bytes: self.0,
        })
    }
}

/// The engine is Linux's alone, so the cases that install it return early elsewhere.
fn linux_store(root: &Path) -> Option<Store> {
    linux_platform(root).map(|platform| Store::new(&platform))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_files_of_one_chip_become_a_staged_build_with_the_launcher() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;

    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    let selected = size(&files, &[PYTHON, COMMON, ONE]);
    assert_eq!(
        (progress.downloaded_bytes, progress.total_bytes),
        (selected, selected)
    );
    // The wheel of the other chip is never asked for.
    assert_eq!(origin.asked(), [whole(PYTHON), whole(COMMON), whole(ONE)]);

    let inventory = store.inventory(RUNTIME).unwrap();
    assert_eq!(inventory.active, None);
    let staged = inventory.staged.unwrap();
    assert_eq!(
        (staged.version.as_str(), staged.download_bytes),
        (VERSION, selected)
    );
    let build = build(&store);
    let launcher = build.join(ENTRYPOINT);
    assert_eq!(fs::read_to_string(&launcher).unwrap(), LAUNCHER);
    assert!(is_runnable_file(&launcher));
    assert!(is_runnable_file(&build.join("python/bin/python3.12")));
    assert!(is_runnable_file(&build.join("python/bin/python3")));
    let site = build.join(SITE);
    for kept in [
        "common/__init__.py",
        "common-1.dist-info/METADATA",
        "pure/module.py",
        "share/doc.txt",
        "shared/__init__.py",
        "shared/one.bin",
    ] {
        assert!(site.join(kept).is_file(), "{kept}");
    }
    for dropped in ["shared/two.bin", "bin", "script", "common-1.data"] {
        assert!(!site.join(dropped).exists(), "{dropped}");
    }
    let slot = slot_path(&store);
    assert!(!slot.join("stage").exists());
    assert!(!slot.join(DOWNLOADS).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_chip_takes_the_whole_list_and_its_numbers() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;
    let every = size(&files, &[PYTHON, COMMON, ONE, TWO]);
    let selection = list(&origin.url, &files).for_chips(&[]).unwrap();
    assert_eq!(selection.download_bytes(), every);
    assert_eq!(
        selection.installed_bytes(),
        files.iter().map(installed_bytes).sum::<u64>()
    );

    let progress = run_to_end(&store, &origin, &files, &[]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    assert_eq!(progress.total_bytes, every);
    let site = build(&store).join(SITE);
    assert!(site.join("shared/one.bin").is_file());
    assert!(site.join("shared/two.bin").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chip_that_the_list_does_not_cover_downloads_and_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;

    let refused = install(
        &store,
        &Handle::current(),
        &list(&origin.url, &files),
        &["gfx1030".to_owned()],
    );
    assert_eq!(refused.err(), Some(Failure::Unqualified));
    assert_eq!(origin.asked(), []);
    assert!(!slot_path(&store).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn wheels_that_cannot_be_put_together_install_nothing() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    for other in [
        entry("shared/__init__.py", b"ANOTHER = 1\n"),
        entry("device_two-1.data/headers/two.h", b"\n"),
    ] {
        let mut files = published(0);
        files[3].bytes = zip(&[other]);
        let origin = Origin::serve(&files).await;
        let progress = run_to_end(&store, &origin, &files, &[]).await;
        assert_eq!(progress.failure, Some(Failure::InvalidArchive));
        nothing_installed(&store);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_hash_installs_nothing_and_only_that_file_is_downloaded_again() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;
    origin.answer(ONE, Answer::Wrong);

    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.failure, Some(Failure::DigestMismatch));
    nothing_installed(&store);
    assert!(!slot_path(&store).join(DOWNLOADS).join(ONE).exists());
    origin.asked();
    let older = slot_path(&store)
        .join(DOWNLOADS)
        .join("older-1-py3-none-any.whl.part");
    fs::write(&older, b"a file of an older list").unwrap();
    // A try that fails leaves the downloads, and among them only the files of this list.
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.failure, Some(Failure::DigestMismatch));
    assert!(!older.exists());
    origin.asked();

    origin.answer(ONE, Answer::Whole);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    assert_eq!(origin.asked(), [whole(ONE)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_try_after_a_break_continues_the_cut_file_and_keeps_the_whole_ones() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;
    origin.answer(ONE, Answer::Cut);

    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.failure, Some(Failure::Download));
    nothing_installed(&store);
    origin.asked();

    origin.answer(ONE, Answer::Whole);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    let half = size(&files, &[ONE]) as usize / 2;
    assert_eq!(origin.asked(), [(ONE.to_owned(), Some(half))]);
    assert_eq!(progress.downloaded_bytes, progress.total_bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_origin_without_ranges_sends_the_cut_file_again_from_the_start() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;
    origin.answer(ONE, Answer::Cut);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.failure, Some(Failure::Download));

    origin.answer(ONE, Answer::NoRanges);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn too_little_free_space_is_said_before_the_first_request() {
    let root = tempfile::tempdir().unwrap();
    let Some(mut platform) = linux_platform(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;
    let selection = list(&origin.url, &files)
        .for_chips(&["gfx1100".to_owned()])
        .unwrap();
    let required = selection.download_bytes() + selection.installed_bytes();

    platform.machine_load = Arc::new(Disk(required - 1));
    let store = Store::new(&platform);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(
        progress.failure,
        Some(Failure::DiskShortage {
            required,
            available: required - 1
        })
    );
    assert_eq!(origin.asked(), []);
    nothing_installed(&store);

    platform.machine_load = Arc::new(Disk(required));
    let store = Store::new(&platform);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_space_check_does_not_ask_for_what_an_earlier_try_already_holds() {
    let root = tempfile::tempdir().unwrap();
    let Some(mut platform) = linux_platform(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;
    origin.answer(ONE, Answer::Wrong);
    let store = Store::new(&platform);
    run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    origin.answer(ONE, Answer::Whole);

    let selection = list(&origin.url, &files)
        .for_chips(&["gfx1100".to_owned()])
        .unwrap();
    platform.machine_load = Arc::new(Disk(size(&files, &[ONE]) + selection.installed_bytes()));
    let store = Store::new(&platform);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_in_the_download_keeps_what_came_for_the_next_try() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(0);
    let origin = Origin::serve(&files).await;
    origin.answer(ONE, Answer::Stall);

    let job = start(&store, &origin, &files, &["gfx1100"]);
    let half = size(&files, &[ONE]) / 2;
    let before = size(&files, &[PYTHON, COMMON]);
    until(|| (job.progress().downloaded_bytes == before + half).then_some(())).await;
    assert!(job.cancel());
    let progress = tokio::time::timeout(Duration::from_secs(10), finished(&job))
        .await
        .expect("a cancel ends a silent download at once");
    assert_eq!(
        (progress.phase, progress.failure),
        (InstallPhase::Cancelled, None)
    );
    nothing_installed(&store);
    origin.asked();

    origin.answer(ONE, Answer::Whole);
    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    assert_eq!(origin.asked(), [(ONE.to_owned(), Some(half as usize))]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_while_unpacking_leaves_no_build() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(4000);
    let origin = Origin::serve(&files).await;

    let job = start(&store, &origin, &files, &["gfx1100"]);
    until(|| (job.progress().phase == InstallPhase::Extracting).then_some(())).await;
    assert!(job.cancel());
    let progress = finished(&job).await;
    assert_eq!(
        (progress.phase, progress.failure),
        (InstallPhase::Cancelled, None)
    );
    nothing_installed(&store);
    origin.asked();

    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    assert_eq!(origin.asked(), []);
}

fn child_name() -> String {
    concat!(module_path!(), "::a_core_that_installs")
        .trim_start_matches("ade_core::")
        .to_owned()
}

/// The core of the case below, in a process of its own, to be killed while it installs.
#[test]
#[ignore = "a_core_that_ends_while_unpacking runs it"]
fn a_core_that_installs() {
    let (Ok(root), Ok(origin)) = (std::env::var(CHILD_ROOT), std::env::var(CHILD_ORIGIN)) else {
        return;
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let Some(store) = linux_store(Path::new(&root)) else {
        return;
    };
    let files = published(4000);
    let job = install(
        &store,
        runtime.handle(),
        &list(&origin, &files),
        &["gfx1100".to_owned()],
    )
    .unwrap();
    runtime.block_on(finished(&job));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_core_that_ends_while_unpacking_leaves_no_build_and_keeps_the_downloads() {
    let root = tempfile::tempdir().unwrap();
    let Some(store) = linux_store(root.path()) else {
        return;
    };
    let files = published(4000);
    let origin = Origin::serve(&files).await;
    let slot = slot_path(&store);

    let mut core = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &child_name(), "--ignored"])
        .env(CHILD_ROOT, root.path())
        .env(CHILD_ORIGIN, &origin.url)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let python = slot.join("stage/unpacked/python/bin/python3.12");
    until(|| python.exists().then_some(())).await;
    core.kill().unwrap();
    core.wait().unwrap();
    // The core ended in the middle: its half tree is there, and no build is listed.
    assert!(slot.join("stage").exists());
    assert_eq!(store.inventory(RUNTIME).unwrap(), Inventory::default());
    assert_eq!(fs::read_dir(slot.join("packages")).unwrap().count(), 0);
    origin.asked();

    let progress = run_to_end(&store, &origin, &files, &["gfx1100"]).await;
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    assert_eq!(origin.asked(), []);
    assert!(!slot.join("stage").exists());
    assert!(build(&store).join(SITE).join("many/3999.py").is_file());
}

#[test]
fn the_pinned_list_gives_each_chip_its_own_files_over_https() {
    let list = FileList::pinned().unwrap();
    let every = list.for_chips(&[]).unwrap();
    assert!(
        every
            .files()
            .all(|file| matches!(download_transport(&file.url), Some(Transport::Https)))
    );
    for chip in [
        "gfx90a", "gfx942", "gfx950", "gfx1100", "gfx1101", "gfx1150", "gfx1151", "gfx1200",
        "gfx1201",
    ] {
        let one = list.for_chips(&[chip.to_owned()]).unwrap();
        // Nine sets of device wheels stand in the whole list; a chip takes its own.
        let sdk: Vec<_> = one
            .wheels
            .iter()
            .filter(|file| file.name.starts_with("rocm_sdk_device_"))
            .map(|file| file.name.as_str())
            .collect();
        assert_eq!(
            sdk,
            [format!(
                "rocm_sdk_device_{chip}-10.0.0-py3-none-linux_x86_64.whl"
            )]
        );
        assert!(one.download_bytes() < every.download_bytes(), "{chip}");
        assert!(one.installed_bytes() < every.installed_bytes(), "{chip}");
    }
    assert!(list.for_chips(&["gfx1036".to_owned()]).is_none());
}
