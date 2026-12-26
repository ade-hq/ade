//! Codex hook trust without `--dangerously-bypass-hook-trust` (3.2): ADE reads the user layer and
//! lists the hooks through `codex app-server`, shows the owner the two listed records, and on
//! approval sends one `config/batchWrite` with exactly the trust of those two keys. Codex computes
//! every hash; ADE never computes one. Anything unexpected leaves trust unwritten and shows the
//! `/hooks` fallback. Runs only in a home where ADE wrote `hooks.json`, with the client stopped.

use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::{
    Approval, Owner, Scope, TargetId, TargetKind,
    codex_hooks::{self, HookRecord},
    fs::HomeFs,
    hashing::{Probe, probe_file, value_hash},
    manifest::{Manifest, ManifestEntry},
};

/// What ADE keeps of `config/read` with `includeLayers: true`: the user layer's version, and
/// whether any `hooks.state` entry's `trusted_hash` joins two hashes with `/`. Everything else is
/// dropped in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserLayer {
    pub version: String,
    pub combined_hash: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// `expectedVersion` no longer matches.
    Conflict,
    Failed,
}

/// The app-server did not start, closed, or answered something ADE cannot read. Its text is
/// never kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unavailable;

/// One running `codex app-server` of the home.
pub trait AppServer {
    fn user_layer(&mut self) -> Result<UserLayer, Unavailable>;
    fn hooks_list(&mut self, cwd: &Path) -> Result<Vec<HookRecord>, Unavailable>;
    /// `config/batchWrite` of `hooks.state."<key>".trusted_hash = "<hash>"` edits.
    fn trust(
        &mut self,
        edits: &[(String, String)],
        expected_version: &str,
    ) -> Result<(), WriteError>;
}

/// Starts `codex app-server` with the home's environment. Each call is one process, which the
/// fixtures count (the process trace).
pub trait Launcher {
    fn start(&self, home: &Path) -> Result<Box<dyn AppServer>, Unavailable>;
}

/// Why trust stays unwritten: the role shows `hooks_pending` and the owner trusts in `/hooks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fallback {
    /// A process of the home runs (1.8): the trust write waits for it, like a projection.
    ClientRunning,
    /// The home has a plugin that is not switched off: ADE starts no app-server there.
    Plugin,
    /// The app-server could not be started or did not answer.
    AppServer,
    /// A `trusted_hash` in the user layer joins two hashes: a batch write would rewrite keys
    /// outside ADE's two.
    CombinedHash,
    /// `hooks.json` is not the file ADE wrote, or changed while it was listed.
    FileChanged,
    /// A listed record is missing, duplicated, disabled or differs in a field (named).
    Record(String),
    /// The records differ from the ones the owner was shown.
    NotAsShown,
    /// The version conflicted twice.
    VersionConflict,
    /// The write was refused.
    WriteFailed,
    /// After the write, the entries are not both enabled and trusted.
    NotTrusted,
}

/// What the dialog shows: the two records as listed, `currentHash` included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub records: Vec<HookRecord>,
    /// Other listed entries that run ADE's forwarder from another file: reported, never trusted.
    pub strays: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// Both entries are listed `trusted` and enabled; the manifest entries of 3.2 step 6.
    Trusted(Vec<ManifestEntry>),
    Fallback(Fallback),
}

pub struct Truster<'a> {
    pub fs: &'a dyn HomeFs,
    pub launcher: &'a dyn Launcher,
    /// The home, canonical.
    pub home: &'a Path,
    /// ADE's data folder, canonical: the forwarder's path.
    pub data: &'a Path,
    /// The manifest that lists ADE's `hooks.json`.
    pub active: &'a Manifest,
    /// No process of the home runs, checked when asked (1.8).
    pub stopped: &'a dyn Fn() -> bool,
    /// The account's lock, held through the write as a projection holds it.
    pub lock: &'a std::sync::Mutex<()>,
}

struct Listed {
    version: String,
    records: Vec<HookRecord>,
    strays: Vec<String>,
}

impl Truster<'_> {
    fn hooks_file(&self) -> PathBuf {
        self.home.join("hooks.json")
    }

    fn file_hash(&self) -> Option<String> {
        match probe_file(self.fs, self.home, &self.hooks_file()) {
            Probe::Present { hash, .. } => Some(hash),
            _ => None,
        }
    }

    /// Steps 1 and 2. `None` carries the fallback.
    fn list(&self) -> Result<(Box<dyn AppServer>, Listed), Fallback> {
        if !(self.stopped)() {
            return Err(Fallback::ClientRunning);
        }
        if codex_hooks::enabled_plugin(self.fs, self.home) {
            return Err(Fallback::Plugin);
        }
        // Only a `hooks.json` the manifest lists as ADE's own is trusted.
        let expected_hash = self
            .active
            .entry(&TargetId::file(self.hooks_file().to_string_lossy()))
            .filter(|entry| entry.owner == Owner::Ade)
            .map(|entry| entry.hash.clone())
            .ok_or(Fallback::FileChanged)?;
        let mut server = self
            .launcher
            .start(self.home)
            .map_err(|Unavailable| Fallback::AppServer)?;
        let layer = server
            .user_layer()
            .map_err(|Unavailable| Fallback::AppServer)?;
        if layer.combined_hash {
            return Err(Fallback::CombinedHash);
        }
        if self.file_hash().as_deref() != Some(expected_hash.as_str()) {
            return Err(Fallback::FileChanged);
        }
        let listed = server
            .hooks_list(self.home)
            .map_err(|Unavailable| Fallback::AppServer)?;
        if self.file_hash().as_deref() != Some(expected_hash.as_str()) {
            return Err(Fallback::FileChanged);
        }
        let mut records = Vec::new();
        for expected in codex_hooks::expected(self.home, self.data) {
            let found: Vec<&HookRecord> = listed
                .iter()
                .filter(|record| record.key == expected.key)
                .collect();
            let [record] = found.as_slice() else {
                return Err(Fallback::Record(expected.key));
            };
            if !codex_hooks::matches(record, &expected) {
                return Err(Fallback::Record(expected.key));
            }
            records.push((*record).clone());
        }
        let strays = listed
            .iter()
            .filter(|record| records.iter().all(|ours| ours.key != record.key))
            .filter(|record| {
                record
                    .command
                    .as_deref()
                    .is_some_and(|command| codex_hooks::names_forwarder(command, self.data))
            })
            .map(|record| record.key.clone())
            .collect();
        Ok((
            server,
            Listed {
                version: layer.version,
                records,
                strays,
            },
        ))
    }

    /// Steps 1 and 2, for the dialog of step 3.
    pub fn review(&self) -> Result<Review, Fallback> {
        let (_, listed) = self.list()?;
        Ok(Review {
            records: listed.records,
            strays: listed.strays,
        })
    }

    /// Steps 4 to 6, after the owner approved `shown`.
    pub fn approve(&self, shown: &Review) -> Trust {
        let _held = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut retried = false;
        loop {
            let (mut server, listed) = match self.list() {
                Ok(listed) => listed,
                Err(fallback) => return Trust::Fallback(fallback),
            };
            if listed.records != shown.records {
                return Trust::Fallback(Fallback::NotAsShown);
            }
            let edits: Vec<(String, String)> = listed
                .records
                .iter()
                .filter(|record| record.trust_status != "trusted")
                .map(|record| (trust_key_path(&record.key), record.current_hash.clone()))
                .collect();
            if !edits.is_empty() {
                match server.trust(&edits, &listed.version) {
                    Ok(()) => {}
                    Err(WriteError::Conflict) if !retried => {
                        retried = true;
                        continue;
                    }
                    Err(WriteError::Conflict) => return Trust::Fallback(Fallback::VersionConflict),
                    Err(WriteError::Failed) => return Trust::Fallback(Fallback::WriteFailed),
                }
            }
            let Ok(after) = server.hooks_list(self.home) else {
                return Trust::Fallback(Fallback::AppServer);
            };
            let trusted = listed.records.iter().all(|ours| {
                after.iter().any(|record| {
                    record.key == ours.key
                        && record.enabled
                        && record.trust_status == "trusted"
                        && record.current_hash == ours.current_hash
                })
            });
            if !trusted {
                return Trust::Fallback(Fallback::NotTrusted);
            }
            return Trust::Trusted(self.entries(&listed.records));
        }
    }

    /// Step 6: the two key paths as ADE keys of `<home>/config.toml` in the Codex trust keys
    /// scope, approved by the dialog.
    fn entries(&self, records: &[HookRecord]) -> Vec<ManifestEntry> {
        let config = self.home.join("config.toml").to_string_lossy().into_owned();
        records
            .iter()
            .map(|record| ManifestEntry {
                path: config.clone(),
                kind: TargetKind::Key,
                key_path: Some(vec![
                    "hooks".into(),
                    "state".into(),
                    record.key.clone(),
                    "trusted_hash".into(),
                ]),
                hash: value_hash(&Value::String(record.current_hash.clone())),
                mode: None,
                scope: Scope::CodexTrustKeys,
                approval: Approval::HookDialog,
                revision: self.active.revision.clone(),
                owner: Owner::Ade,
            })
            .collect()
    }
}

/// The manifest after a trust write: the active one with the two trust keys, under the next
/// number. Codex wrote the keys; ADE records them.
pub fn with_trust(active: &Manifest, n: u64, entries: Vec<ManifestEntry>) -> Manifest {
    let mut manifest = active.clone();
    manifest.n = n;
    manifest
        .entries
        .retain(|entry| entry.scope != Scope::CodexTrustKeys);
    manifest.entries.extend(entries);
    manifest
}

/// The `config/batchWrite` key path of one hook's trust.
pub fn trust_key_path(key: &str) -> String {
    format!("hooks.state.{}.trusted_hash", Value::String(key.to_owned()))
}

/// The production launcher: `<codex> app-server` with `CODEX_HOME` set to the home, over its
/// stdio. The process is ended when the server is dropped, or after `DEADLINE` at the latest.
pub struct ProcessLauncher {
    pub program: PathBuf,
}

const DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

struct ChildServer {
    child: std::sync::Arc<std::sync::Mutex<std::process::Child>>,
    server: StdioAppServer<std::io::BufReader<std::process::ChildStdout>, std::process::ChildStdin>,
}

impl Drop for ChildServer {
    fn drop(&mut self) {
        let mut child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl AppServer for ChildServer {
    fn user_layer(&mut self) -> Result<UserLayer, Unavailable> {
        self.server.user_layer()
    }

    fn hooks_list(&mut self, cwd: &Path) -> Result<Vec<HookRecord>, Unavailable> {
        self.server.hooks_list(cwd)
    }

    fn trust(
        &mut self,
        edits: &[(String, String)],
        expected_version: &str,
    ) -> Result<(), WriteError> {
        self.server.trust(edits, expected_version)
    }
}

impl Launcher for ProcessLauncher {
    fn start(&self, home: &Path) -> Result<Box<dyn AppServer>, Unavailable> {
        let mut command = std::process::Command::new(&self.program);
        let mut child = ade_platform::without_console(&mut command)
            .arg("app-server")
            .env("CODEX_HOME", home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| Unavailable)?;
        let input = child.stdin.take().ok_or(Unavailable)?;
        let output = child.stdout.take().ok_or(Unavailable)?;
        let child = std::sync::Arc::new(std::sync::Mutex::new(child));
        let watched = std::sync::Arc::downgrade(&child);
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            while let Some(child) = watched.upgrade() {
                let mut child = child
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                if started.elapsed() >= DEADLINE {
                    let _ = child.kill();
                    return;
                }
                drop(child);
                std::thread::park_timeout(std::time::Duration::from_millis(100));
            }
        });
        let server = match StdioAppServer::open(std::io::BufReader::new(output), input) {
            Ok(server) => server,
            Err(Unavailable) => {
                let mut child = child
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _ = child.kill();
                let _ = child.wait();
                return Err(Unavailable);
            }
        };
        Ok(Box::new(ChildServer { child, server }))
    }
}

/// `codex app-server` over its stdio, one JSON-RPC message per line.
pub struct StdioAppServer<R: BufRead, W: Write> {
    output: R,
    input: W,
    next: u64,
    budget: usize,
}

const OUTPUT_BYTES: usize = 4 * 1024 * 1024;

impl<R: BufRead, W: Write> StdioAppServer<R, W> {
    /// Sends `initialize` and `initialized`.
    pub fn open(output: R, input: W) -> Result<Self, Unavailable> {
        let mut server = StdioAppServer {
            output,
            input,
            next: 0,
            budget: OUTPUT_BYTES,
        };
        server.call(
            "initialize",
            json!({"clientInfo": {"name": "ade", "title": "ADE", "version": env!("CARGO_PKG_VERSION")}}),
        )?;
        server.send(&json!({"method": "initialized"}))?;
        Ok(server)
    }

    fn send(&mut self, message: &Value) -> Result<(), Unavailable> {
        let mut line = serde_json::to_vec(message).map_err(|_| Unavailable)?;
        line.push(b'\n');
        self.input.write_all(&line).map_err(|_| Unavailable)?;
        self.input.flush().map_err(|_| Unavailable)
    }

    /// The result of a request, or its error object; notifications and requests from the server
    /// are skipped. Input text is never logged.
    fn request(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<Result<Value, Value>, Unavailable> {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"id": id, "method": method, "params": params}))?;
        loop {
            let mut line = Vec::new();
            let read = self
                .output
                .read_until(b'\n', &mut line)
                .map_err(|_| Unavailable)?;
            if read == 0 || read > self.budget {
                return Err(Unavailable);
            }
            self.budget -= read;
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(Value::as_u64) != Some(id)
                || message.get("method").is_some()
            {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Ok(Err(error.clone()));
            }
            return message.get("result").cloned().map(Ok).ok_or(Unavailable);
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Unavailable> {
        self.request(method, params)?.map_err(|_| Unavailable)
    }
}

fn text(value: &Value, name: &str) -> Option<String> {
    value.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// An optional field of the pinned `hooks/list` shape: absent or null is `None`; any other type
/// makes the whole record malformed, never `None`.
fn optional<T>(value: &Value, name: &str, read: fn(&Value) -> Option<T>) -> Option<Option<T>> {
    match value.get(name) {
        None | Some(Value::Null) => Some(None),
        Some(field) => read(field).map(Some),
    }
}

fn as_text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn record(value: &Value) -> Option<HookRecord> {
    Some(HookRecord {
        key: text(value, "key")?,
        event_name: text(value, "eventName")?,
        matcher: optional(value, "matcher", as_text)?,
        handler_type: text(value, "handlerType")?,
        command: optional(value, "command", as_text)?,
        is_async: value.get("async")?.as_bool()?,
        timeout_sec: optional(value, "timeoutSec", Value::as_u64)?,
        status_message: optional(value, "statusMessage", as_text)?,
        additional_context_limit: optional(value, "additionalContextLimit", Value::as_u64)?,
        source_path: text(value, "sourcePath")?,
        source: text(value, "source")?,
        plugin_id: optional(value, "pluginId", as_text)?,
        is_managed: value.get("isManaged")?.as_bool()?,
        enabled: value.get("enabled")?.as_bool()?,
        current_hash: text(value, "currentHash")?,
        trust_status: text(value, "trustStatus")?,
    })
}

impl<R: BufRead, W: Write> AppServer for StdioAppServer<R, W> {
    fn user_layer(&mut self) -> Result<UserLayer, Unavailable> {
        let result = self.call("config/read", json!({"includeLayers": true}))?;
        let layer = result
            .get("layers")
            .and_then(Value::as_array)
            .and_then(|layers| {
                layers.iter().find(|layer| {
                    layer.pointer("/name/type").and_then(Value::as_str) == Some("user")
                })
            })
            .ok_or(Unavailable)?;
        let version = text(layer, "version").ok_or(Unavailable)?;
        let combined_hash = layer
            .pointer("/config/hooks/state")
            .and_then(Value::as_object)
            .is_some_and(|state| {
                state.values().any(|entry| {
                    entry
                        .get("trusted_hash")
                        .and_then(Value::as_str)
                        .is_some_and(|hash| hash.contains('/'))
                })
            });
        Ok(UserLayer {
            version,
            combined_hash,
        })
    }

    fn hooks_list(&mut self, cwd: &Path) -> Result<Vec<HookRecord>, Unavailable> {
        let result = self.call("hooks/list", json!({"cwds": [cwd.to_string_lossy()]}))?;
        let entries = result
            .get("data")
            .and_then(Value::as_array)
            .ok_or(Unavailable)?;
        let mut records = Vec::new();
        for entry in entries {
            for hook in entry
                .get("hooks")
                .and_then(Value::as_array)
                .ok_or(Unavailable)?
            {
                records.push(record(hook).ok_or(Unavailable)?);
            }
        }
        Ok(records)
    }

    fn trust(
        &mut self,
        edits: &[(String, String)],
        expected_version: &str,
    ) -> Result<(), WriteError> {
        let edits: Vec<Value> = edits
            .iter()
            .map(|(key_path, hash)| json!({"keyPath": key_path, "value": hash, "mergeStrategy": "replace"}))
            .collect();
        match self.request(
            "config/batchWrite",
            json!({"edits": edits, "filePath": null, "expectedVersion": expected_version}),
        ) {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => {
                let code = error.to_string().to_ascii_lowercase();
                if code.contains("version") && code.contains("conflict") {
                    Err(WriteError::Conflict)
                } else {
                    Err(WriteError::Failed)
                }
            }
            Err(Unavailable) => Err(WriteError::Failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        collections::BTreeMap,
        rc::Rc,
        sync::{Arc, Mutex},
    };

    use super::*;
    use crate::homes::{StdFs, hashing::sha256_hex};

    const ACCOUNT: &str = "0193f0e8-1111-7222-8333-444455556666";

    /// A fake app-server holding the user `config.toml`'s `hooks.state` and the listed hooks.
    #[derive(Default)]
    struct Codex {
        version: u64,
        trusted: BTreeMap<String, String>,
        combined: bool,
        conflicts: usize,
        records: Vec<HookRecord>,
        writes: Vec<Vec<(String, String)>>,
        lists: usize,
    }

    struct Server(Rc<RefCell<Codex>>);

    impl AppServer for Server {
        fn user_layer(&mut self) -> Result<UserLayer, Unavailable> {
            let codex = self.0.borrow();
            Ok(UserLayer {
                version: codex.version.to_string(),
                combined_hash: codex.combined,
            })
        }

        fn hooks_list(&mut self, _cwd: &Path) -> Result<Vec<HookRecord>, Unavailable> {
            let mut codex = self.0.borrow_mut();
            codex.lists += 1;
            let trusted = codex.trusted.clone();
            Ok(codex
                .records
                .iter()
                .cloned()
                .map(|mut record| {
                    if trusted.get(&trust_key_path(&record.key)) == Some(&record.current_hash) {
                        record.trust_status = "trusted".into();
                    }
                    record
                })
                .collect())
        }

        fn trust(&mut self, edits: &[(String, String)], expected: &str) -> Result<(), WriteError> {
            let mut codex = self.0.borrow_mut();
            if codex.conflicts > 0 {
                codex.conflicts -= 1;
                codex.version += 1;
                return Err(WriteError::Conflict);
            }
            if expected != codex.version.to_string() {
                return Err(WriteError::Conflict);
            }
            codex.writes.push(edits.to_vec());
            for (key, hash) in edits {
                codex.trusted.insert(key.clone(), hash.clone());
            }
            codex.version += 1;
            Ok(())
        }
    }

    struct Starts {
        codex: Rc<RefCell<Codex>>,
        started: RefCell<usize>,
    }

    impl Launcher for Starts {
        fn start(&self, _home: &Path) -> Result<Box<dyn AppServer>, Unavailable> {
            *self.started.borrow_mut() += 1;
            Ok(Box::new(Server(Rc::clone(&self.codex))))
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
        manifest: Manifest,
        fs: StdFs,
    }

    fn make() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("accounts/codex").join(ACCOUNT);
        let data = root.join("data");
        std::fs::create_dir_all(&home).unwrap();
        let bytes = codex_hooks::compose(&data, None).unwrap();
        std::fs::write(home.join("hooks.json"), &bytes).unwrap();
        let manifest = Manifest {
            account_id: ACCOUNT.into(),
            n: 1,
            revision: "r1".into(),
            generator: "rulesync@46.0.0".into(),
            entries: vec![ManifestEntry {
                path: home.join("hooks.json").to_string_lossy().into_owned(),
                kind: TargetKind::File,
                key_path: None,
                hash: sha256_hex(&bytes),
                mode: Some(0o644),
                scope: Scope::CreatedHome,
                approval: Approval::CreatedHomeConsent,
                revision: "r1".into(),
                owner: Owner::Ade,
            }],
        };
        let paths: Arc<dyn ade_platform::Paths> =
            ade_platform::fake::test_paths(&root, "t1").unwrap();
        Fixture {
            _dir: dir,
            home,
            data,
            manifest,
            fs: StdFs::new(paths),
        }
    }

    fn listed(fixture: &Fixture) -> Vec<HookRecord> {
        codex_hooks::expected(&fixture.home, &fixture.data)
            .into_iter()
            .enumerate()
            .map(|(index, mut record)| {
                record.current_hash = format!("sha256:{index}");
                record.trust_status = "untrusted".into();
                record
            })
            .collect()
    }

    fn codex(records: Vec<HookRecord>) -> Rc<RefCell<Codex>> {
        Rc::new(RefCell::new(Codex {
            records,
            ..Codex::default()
        }))
    }

    static LOCK: Mutex<()> = Mutex::new(());

    fn stopped() -> bool {
        true
    }

    fn running() -> bool {
        false
    }

    fn trust_for<'a>(fixture: &'a Fixture, launcher: &'a dyn Launcher) -> Truster<'a> {
        Truster {
            fs: &fixture.fs,
            launcher,
            home: &fixture.home,
            data: &fixture.data,
            active: &fixture.manifest,
            stopped: &stopped,
            lock: &LOCK,
        }
    }

    #[test]
    fn a_running_client_leaves_trust_unwritten_and_starts_no_app_server() {
        let fixture = make();
        let launcher = Starts {
            codex: codex(listed(&fixture)),
            started: RefCell::new(0),
        };
        let truster = Truster {
            stopped: &running,
            ..trust_for(&fixture, &launcher)
        };
        assert_eq!(truster.review(), Err(Fallback::ClientRunning));
        assert_eq!(*launcher.started.borrow(), 0);
    }

    /// The real launcher never runs the program in a home with an enabled plugin.
    #[test]
    fn an_enabled_plugin_never_starts_the_real_app_server() {
        if !Path::new("/bin/sh").exists() {
            ade_platform::fixture_fs::left_out("the executable fixture requires /bin/sh");
            return;
        }
        let fixture = make();
        std::fs::write(
            fixture.home.join("config.toml"),
            "[plugins.\"demo@market\"]\nenabled = true\n",
        )
        .unwrap();
        std::fs::create_dir_all(&fixture.data).unwrap();
        let marker = fixture.data.join("started");
        let program = fixture.data.join("codex");
        ade_platform::fixture_fs::write_script(
            &program,
            &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
            0o755,
        )
        .unwrap();
        ade_platform::set_permission_bits(&program, 0o755).unwrap();
        let launcher = ProcessLauncher { program };
        let truster = trust_for(&fixture, &launcher);
        assert_eq!(truster.review(), Err(Fallback::Plugin));
        assert!(!marker.exists());
    }

    /// A `hooks/list` answer whose record has a field of the wrong type is a mismatch, never a
    /// record with that field missing.
    #[test]
    fn a_malformed_record_makes_the_listing_unavailable() {
        for (name, wrong) in [
            ("timeoutSec", json!("5")),
            ("matcher", json!(1)),
            ("pluginId", json!(false)),
            ("command", json!({})),
        ] {
            let (server_reads, client_writes) = std::io::pipe().unwrap();
            let (client_reads, server_writes) = std::io::pipe().unwrap();
            let mut hook = json!({
                "key": "/h/hooks.json:session_start:0:0", "eventName": "sessionStart",
                "matcher": null, "handlerType": "command", "command": "exec x", "async": false,
                "timeoutSec": 5, "statusMessage": null, "additionalContextLimit": null,
                "sourcePath": "/h/hooks.json", "source": "user", "pluginId": null,
                "enabled": true, "isManaged": false, "currentHash": "sha256:c",
                "trustStatus": "untrusted"});
            hook[name] = wrong;
            let server = std::thread::spawn(move || {
                let mut reader = std::io::BufReader::new(server_reads);
                let mut writer = server_writes;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    let message: Value = serde_json::from_str(&line).unwrap();
                    let Some(id) = message.get("id") else {
                        continue;
                    };
                    let result = match message["method"].as_str() {
                        Some("hooks/list") => json!({"data": [{"cwd": "/h", "hooks": [hook],
                            "warnings": [], "errors": []}]}),
                        _ => json!({}),
                    };
                    writeln!(writer, "{}", json!({"id": id, "result": result})).unwrap();
                }
            });
            let mut client =
                StdioAppServer::open(std::io::BufReader::new(client_reads), client_writes).unwrap();
            assert_eq!(
                client.hooks_list(Path::new("/h")),
                Err(Unavailable),
                "{name}"
            );
            drop(client);
            server.join().unwrap();
        }
    }

    #[test]
    fn the_two_ade_keys_reach_trusted_and_no_other_key_is_written() {
        let fixture = make();
        let launcher = Starts {
            codex: codex(listed(&fixture)),
            started: RefCell::new(0),
        };
        let truster = trust_for(&fixture, &launcher);
        let shown = truster.review().unwrap();
        assert_eq!(shown.records.len(), 2);
        let Trust::Trusted(entries) = truster.approve(&shown) else {
            panic!("trust was not written");
        };
        let codex = launcher.codex.borrow();
        assert_eq!(codex.writes.len(), 1);
        let keys: Vec<&str> = codex.writes[0]
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        let home = fixture
            .home
            .join("hooks.json")
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            keys,
            [
                trust_key_path(&format!("{home}:session_start:0:0")),
                trust_key_path(&format!("{home}:permission_request:0:0"))
            ]
        );
        assert_eq!(codex.trusted.len(), 2);
        assert!(
            entries
                .iter()
                .all(|entry| entry.scope == Scope::CodexTrustKeys
                    && entry.approval == Approval::HookDialog)
        );
    }

    #[test]
    fn any_difference_leaves_trust_unwritten() {
        type Change = fn(&mut Vec<HookRecord>);
        let changes: [(&str, Change, Fallback); 4] = [
            (
                "command",
                |records| records[0].command = Some("exec other".into()),
                Fallback::Record(String::new()),
            ),
            (
                "disabled",
                |records| records[1].enabled = false,
                Fallback::Record(String::new()),
            ),
            (
                "missing",
                |records| {
                    records.pop();
                },
                Fallback::Record(String::new()),
            ),
            (
                "matcher",
                |records| records[0].matcher = Some("*".into()),
                Fallback::Record(String::new()),
            ),
        ];
        for (name, change, _) in changes {
            let fixture = make();
            let mut records = listed(&fixture);
            change(&mut records);
            let launcher = Starts {
                codex: codex(records),
                started: RefCell::new(0),
            };
            let outcome = trust_for(&fixture, &launcher).review();
            assert!(
                matches!(outcome, Err(Fallback::Record(_))),
                "{name}: {outcome:?}"
            );
            assert!(launcher.codex.borrow().writes.is_empty(), "{name}");
        }

        // A combined plugin hash in the user layer.
        let fixture = make();
        let launcher = Starts {
            codex: codex(listed(&fixture)),
            started: RefCell::new(0),
        };
        launcher.codex.borrow_mut().combined = true;
        assert_eq!(
            trust_for(&fixture, &launcher).review(),
            Err(Fallback::CombinedHash)
        );

        // A changed hooks.json.
        let fixture = make();
        std::fs::write(fixture.home.join("hooks.json"), b"{}\n").unwrap();
        let launcher = Starts {
            codex: codex(listed(&fixture)),
            started: RefCell::new(0),
        };
        assert_eq!(
            trust_for(&fixture, &launcher).review(),
            Err(Fallback::FileChanged)
        );
        assert!(launcher.codex.borrow().writes.is_empty());
    }

    #[test]
    fn a_version_conflict_is_retried_once() {
        let fixture = make();
        let launcher = Starts {
            codex: codex(listed(&fixture)),
            started: RefCell::new(0),
        };
        launcher.codex.borrow_mut().conflicts = 1;
        let truster = trust_for(&fixture, &launcher);
        let shown = truster.review().unwrap();
        assert!(matches!(truster.approve(&shown), Trust::Trusted(_)));

        let fixture = make();
        let launcher = Starts {
            codex: codex(listed(&fixture)),
            started: RefCell::new(0),
        };
        launcher.codex.borrow_mut().conflicts = 2;
        let truster = trust_for(&fixture, &launcher);
        let shown = truster.review().unwrap();
        assert_eq!(
            truster.approve(&shown),
            Trust::Fallback(Fallback::VersionConflict)
        );
        assert!(launcher.codex.borrow().writes.is_empty());
    }

    #[test]
    fn an_enabled_plugin_starts_no_app_server() {
        let fixture = make();
        std::fs::write(
            fixture.home.join("config.toml"),
            "[plugins.\"demo@market\"]\nenabled = true\n",
        )
        .unwrap();
        let launcher = Starts {
            codex: codex(listed(&fixture)),
            started: RefCell::new(0),
        };
        let truster = trust_for(&fixture, &launcher);
        assert_eq!(truster.review(), Err(Fallback::Plugin));
        assert_eq!(
            truster.approve(&Review {
                records: Vec::new(),
                strays: Vec::new()
            }),
            Trust::Fallback(Fallback::Plugin)
        );
        assert_eq!(*launcher.started.borrow(), 0);

        // A plugin folder with an entry counts too.
        std::fs::write(fixture.home.join("config.toml"), "").unwrap();
        std::fs::create_dir_all(fixture.home.join("plugins/cache")).unwrap();
        assert_eq!(truster.review(), Err(Fallback::Plugin));
        assert_eq!(*launcher.started.borrow(), 0);
    }

    /// The stdio client against a scripted server: the requests it sends and the records it reads.
    #[test]
    fn the_stdio_client_speaks_the_app_server_protocol() {
        let (server_reads, client_writes) = std::io::pipe().unwrap();
        let (client_reads, server_writes) = std::io::pipe().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let server = std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(server_reads);
            let mut writer = server_writes;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let message: Value = serde_json::from_str(&line).unwrap();
                let method = message["method"].as_str().unwrap().to_owned();
                log.lock().unwrap().push(method.clone());
                let Some(id) = message.get("id") else {
                    continue;
                };
                let result = match method.as_str() {
                    "initialize" => json!({}),
                    "config/read" => json!({"layers": [
                        {"name": {"type": "system", "file": "/etc/codex/config.toml"}, "version": "s", "config": {}},
                        {"name": {"type": "user", "file": "/h/config.toml"}, "version": "v7",
                         "config": {"hooks": {"state": {"k": {"trusted_hash": "sha256:a/sha256:b"}}}}}]}),
                    "hooks/list" => json!({"data": [{"cwd": "/h", "hooks": [{
                        "key": "/h/hooks.json:session_start:0:0", "eventName": "sessionStart",
                        "matcher": null, "handlerType": "command", "command": "exec x", "async": false,
                        "timeoutSec": 5, "statusMessage": null, "additionalContextLimit": null,
                        "sourcePath": "/h/hooks.json", "source": "user", "pluginId": null,
                        "enabled": true, "isManaged": false, "currentHash": "sha256:c",
                        "trustStatus": "untrusted"}], "warnings": [], "errors": []}]}),
                    _ => {
                        let reply = json!({"id": id, "error": {"code": -32600, "message": "config version conflict"}});
                        writeln!(writer, "{reply}").unwrap();
                        continue;
                    }
                };
                writeln!(writer, "{}", json!({"id": id, "result": result})).unwrap();
            }
        });
        let mut client =
            StdioAppServer::open(std::io::BufReader::new(client_reads), client_writes).unwrap();
        assert_eq!(
            client.user_layer().unwrap(),
            UserLayer {
                version: "v7".into(),
                combined_hash: true
            }
        );
        let records = client.hooks_list(Path::new("/h")).unwrap();
        assert_eq!(records[0].key, "/h/hooks.json:session_start:0:0");
        assert_eq!(records[0].timeout_sec, Some(5));
        assert_eq!(
            client.trust(&[("k".into(), "h".into())], "v7"),
            Err(WriteError::Conflict)
        );
        drop(client);
        server.join().unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "initialize",
                "initialized",
                "config/read",
                "hooks/list",
                "config/batchWrite"
            ]
        );
    }
}
