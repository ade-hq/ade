//! Fakes for the S11-d tests: a `basic-memory` program that records how it is started, a fake
//! Python, and a fake machine (home, data folder, his config folder). Nothing here touches the real
//! machine's Basic Memory: every path is inside a temporary folder.
#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use ade_memory::{config::EnvMap, launcher::Spawn};

/// The fakes are shell scripts, so the tests that start them run on Linux and macOS and return at
/// once on Windows, where the unit tests of the crate still run.
pub fn posix() -> bool {
    ade_platform::host_os() != ade_platform::HostOs::Windows
}

pub const FAKE_BM: &str = include_str!("fake-basic-memory.sh");
pub const FAKE_PY: &str = include_str!("fake-python.sh");

pub fn write_script(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // The writer lives in a separate process, so another test's fork cannot inherit it.
    let mut writer = Command::new("sh")
        .args(["-c", "cat > \"$1\"", "ade-fixture"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writer
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    assert!(writer.wait().unwrap().success());
    ade_platform::fixture_fs::set_file_mode(path, 0o755).unwrap();
}

/// Make everything under `path` writable again, so a temporary folder can be removed.
pub fn unlock(path: &Path) {
    let _ = Command::new("chmod").args(["-R", "u+w"]).arg(path).status();
}

pub struct Machine {
    pub root: tempfile::TempDir,
    pub home: PathBuf,
    pub data: PathBuf,
    /// The fake uv tool environment: `bin/basic-memory` and `lib/python3.12/site-packages/...`.
    pub tool: PathBuf,
    /// His config folder, `~/.basic-memory`.
    pub config: PathBuf,
    pub record: PathBuf,
    /// Every path the fake `basic-memory` wrote, one per line, kept outside his config folder.
    pub writes: PathBuf,
}

impl Drop for Machine {
    fn drop(&mut self) {
        unlock(self.root.path());
    }
}

impl Machine {
    /// A machine with a fake Basic Memory of `version` on `PATH` (`None`: none installed).
    pub fn new(version: Option<&str>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let machine = Self {
            home: base.join("home"),
            data: base.join("data"),
            tool: base.join("uv-tool"),
            config: base.join("home").join(".basic-memory"),
            record: base.join("record.txt"),
            writes: base.join("writes.txt"),
            root,
        };
        fs::create_dir_all(&machine.home).unwrap();
        fs::create_dir_all(&machine.data).unwrap();
        if let Some(version) = version {
            write_script(&machine.tool.join("bin").join("basic-memory"), FAKE_BM);
            fs::create_dir_all(
                machine
                    .tool
                    .join("lib/python3.12/site-packages")
                    .join(format!("basic_memory-{version}.dist-info")),
            )
            .unwrap();
        }
        machine
    }

    /// The environment of an ADE process on this machine, with inherited Basic Memory variables
    /// that must never reach the program.
    pub fn env(&self) -> EnvMap {
        let mut env = EnvMap::new();
        let path = format!("{}:/usr/bin:/bin", self.tool.join("bin").display());
        for (name, value) in [
            ("PATH", path.as_str()),
            ("HOME", self.home.to_str().unwrap()),
            ("FAKE_BM_RECORD", self.record.to_str().unwrap()),
            ("FAKE_BM_WRITES", self.writes.to_str().unwrap()),
            ("BASIC_MEMORY_HOME", "/inherited/home"),
            ("BASIC_MEMORY_PROJECT", "inherited"),
            ("BASIC_MEMORY_MCP_PROJECT", "inherited"),
            ("BASIC_MEMORY_FORCE_CLOUD", "true"),
            ("BASIC_MEMORY_AUTO_UPDATE", "true"),
        ] {
            env.insert(name.into(), value.into());
        }
        env
    }

    /// His `config.json` as the fake writes it, with `projects.txt` for the fake's own use.
    pub fn seed_config(&self, names: &[&str], project_root: Option<&str>) {
        fs::create_dir_all(&self.config).unwrap();
        let projects: Vec<String> = names
            .iter()
            .map(|n| {
                format!(
                    r#""{n}": {{"path": "{}", "mode": "local"}}"#,
                    self.seeded_path(n).display()
                )
            })
            .collect();
        let root = project_root
            .map(|r| format!(r#", "project_root": "{r}""#))
            .unwrap_or_default();
        fs::write(
            self.config.join("config.json"),
            format!(
                r#"{{"projects": {{{}}}, "auto_update": false, "database_backend": "sqlite"{root}}}
"#,
                projects.join(", ")
            ),
        )
        .unwrap();
        fs::write(
            self.config.join("projects.txt"),
            names
                .iter()
                .map(|n| format!("{n}|{}\n", self.seeded_path(n).display()))
                .collect::<String>(),
        )
        .unwrap();
    }

    /// The folder a seeded project of his has.
    pub fn seeded_path(&self, name: &str) -> PathBuf {
        self.config.join("notes").join(name)
    }

    /// A project row in his database (`memory.db`, as Basic Memory's SQLite file has it) with no
    /// entry in `config.json`: what a `project add` leaves when it stopped between the two writes.
    pub fn seed_row(&self, name: &str, path: &Path) {
        fs::create_dir_all(&self.config).unwrap();
        let db = rusqlite::Connection::open(self.config.join("memory.db")).unwrap();
        db.execute_batch("CREATE TABLE IF NOT EXISTS project (name TEXT UNIQUE, path TEXT)")
            .unwrap();
        db.execute(
            "INSERT INTO project (name, path) VALUES (?1, ?2)",
            [name, path.to_str().unwrap()],
        )
        .unwrap();
        drop(db);
        let mut rows = fs::read_to_string(self.config.join("rows.txt")).unwrap_or_default();
        rows.push_str(&format!("{name}|{}\n", path.display()));
        fs::write(self.config.join("rows.txt"), rows).unwrap();
    }

    /// The paths the fake reported writing, in order.
    pub fn written(&self) -> Vec<PathBuf> {
        fs::read_to_string(&self.writes)
            .unwrap_or_default()
            .lines()
            .map(PathBuf::from)
            .collect()
    }

    /// Lock his config folder against everyone but the vendor's program (which unlocks it itself).
    pub fn lock_config(&self) {
        let _ = Command::new("chmod")
            .args(["-R", "a-w"])
            .arg(&self.config)
            .status();
    }

    pub fn invocations(&self) -> Vec<Invocation> {
        let Ok(text) = fs::read_to_string(&self.record) else {
            return Vec::new();
        };
        let mut all = Vec::new();
        let mut current: Option<Invocation> = None;
        for line in text.lines() {
            if let Some(args) = line.strip_prefix("run: ") {
                current = Some(Invocation {
                    args: args.to_owned(),
                    ..Invocation::default()
                });
            } else if line == "end" {
                all.extend(current.take());
            } else if let Some(invocation) = current.as_mut() {
                if let Some(value) = line.strip_prefix("stdin_tty=") {
                    invocation.stdin_tty = value == "1";
                } else if let Some(value) = line.strip_prefix("stdout_tty=") {
                    invocation.stdout_tty = value == "1";
                } else if let Some(pair) = line.strip_prefix("env: ") {
                    let (name, value) = pair.split_once('=').unwrap();
                    invocation.env.insert(name.to_owned(), value.to_owned());
                }
            } else if let Some(folder) = line.strip_prefix("folder: ") {
                // The fake writes this after the block of the run it belongs to.
                if let Some(last) = all.last_mut() {
                    last.folder = Some(folder.to_owned());
                }
            }
        }
        all
    }
}

#[derive(Debug, Default)]
pub struct Invocation {
    pub args: String,
    pub stdin_tty: bool,
    pub stdout_tty: bool,
    pub env: BTreeMap<String, String>,
    pub folder: Option<String>,
}

/// Every file under `dir` with its size and content, to compare before and after.
pub fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                into.insert(format!("{name}/"), Vec::new());
                walk(base, &path, into);
            } else {
                into.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    let mut into = BTreeMap::new();
    if dir.exists() {
        walk(dir, dir, &mut into);
    }
    into
}

/// The Hub cache folder of the model's repository in the runtime's cache under `data`.
pub fn model_repo(data: &Path) -> PathBuf {
    ade_memory::bundled::fastembed_cache(data).join(ade_memory::bundled::EMBEDDING_CACHE_FOLDER)
}

/// A snapshot `revision` of the model with `files` (synthetic contents), and the ref `main` naming
/// it when `select` is set, as the Hub client lays its cache out.
pub fn write_snapshot(data: &Path, revision: &str, files: &[&str], select: bool) {
    let repo = model_repo(data);
    let snapshot = repo.join("snapshots").join(revision);
    fs::create_dir_all(&snapshot).unwrap();
    for name in files {
        fs::write(snapshot.join(name), b"synthetic").unwrap();
    }
    if select {
        fs::create_dir_all(repo.join("refs")).unwrap();
        fs::write(repo.join("refs").join("main"), revision).unwrap();
    }
}

/// The embedding model complete in the runtime's cache under `data`, selected by `refs/main`.
pub fn install_model(data: &Path) {
    write_snapshot(
        data,
        "0123456789abcdef",
        &ade_memory::bundled::EMBEDDING_FILES,
        true,
    );
}

/// The SHA-256 of every file under `dir` (and a marker for each folder), keyed by its full path.
pub fn hashes(dir: &Path) -> BTreeMap<PathBuf, String> {
    use sha2::{Digest, Sha256};
    snapshot(dir)
        .into_iter()
        .map(|(name, bytes)| {
            let digest: String = Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            (dir.join(name), digest)
        })
        .collect()
}

/// Start a spawn spec as a client would, send `input`, close stdin and return stdout.
pub fn talk(spawn: &Spawn, input: &str) -> String {
    let mut child = Command::new(&spawn.program)
        .args(&spawn.args)
        .env_clear()
        .envs(&spawn.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child.wait().unwrap();
    out
}
