//! Account key operations through the real core with a local stand-in for the vendor and key store.
#![cfg(feature = "test-loopback")]

#[allow(dead_code)]
mod service_helpers;

use std::{
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_core::{supervisor::run_with_account_key_vendor, wire::accounts::AccountClient};
use ade_platform::{
    BaseEnvironment, Environment, Interaction, IpcStream, Platform, PlatformError, SecretKey,
    SecretList, SecretStore, SecretStoreState, SecretValue, ShellInfo, Shells,
    fake::{FakeConfig, FakeHandle, PromptAnswer, platform},
};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use tracing::level_filters::LevelFilter;
use url::Url;
use uuid::Uuid;

struct Vendor {
    origin: Url,
    task: JoinHandle<()>,
}

impl Vendor {
    fn start(replies: Vec<(&str, u16)>) -> Self {
        Self::serve(false, replies, None)
    }

    fn openai(replies: Vec<(&str, u16)>) -> Self {
        Self::serve(true, replies, None)
    }

    fn serve(openai: bool, replies: Vec<(&str, u16)>, redirect: Option<SocketAddr>) -> Self {
        let (key_header, key_prefix, organization) = if openai {
            (
                "authorization",
                "Bearer ",
                "OpenAI-Organization: stand-in-org-a2d8",
            )
        } else {
            (
                "x-api-key",
                "",
                "Anthropic-Organization-Id: stand-in-org-b1c9",
            )
        };
        let replies: Vec<_> = replies
            .into_iter()
            .map(|(key, status)| (key.to_owned(), status))
            .collect();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let task = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(16);
            for (expected, status) in replies {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => panic!("stand-in could not accept a request: {error}"),
                    }
                };
                // Windows can inherit the listener's nonblocking mode on accept.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("GET /v1/models?") || line.starts_with("GET /v1/models "));
                let mut found = false;
                loop {
                    line.clear();
                    let size = reader.read_line(&mut line).unwrap();
                    assert!(size != 0, "stand-in received an incomplete request");
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case(key_header)
                    {
                        found = value.trim().strip_prefix(key_prefix) == Some(expected.as_str());
                    }
                }
                assert!(found, "stand-in did not receive the expected key");
                let (result, body) = match (status, openai) {
                    (200, true) => (
                        "200 OK",
                        r#"{"object":"list","data":[{"object":"model","id":"test-model"},{"object":"model","id":"vendor-only"}]}"#,
                    ),
                    (200, false) => (
                        "200 OK",
                        r#"{"data":[{"type":"model","id":"test-model","display_name":"Test model","lifecycle":"active"}],"has_more":false}"#,
                    ),
                    (429, _) => (
                        "429 Too Many Requests",
                        r#"{"error":{"type":"rate_limit_error"}}"#,
                    ),
                    (302, _) => ("302 Found", "{}"),
                    _ => (
                        "401 Unauthorized",
                        r#"{"error":{"type":"authentication_error"}}"#,
                    ),
                };
                let retry = if status == 429 {
                    "Retry-After: 60\r\n"
                } else {
                    ""
                };
                let location = redirect.map_or_else(String::new, |address| {
                    format!("Location: http://{address}/v1/models\r\n")
                });
                write!(
                    stream,
                    "HTTP/1.1 {result}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{organization}\r\n{retry}{location}Connection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        Self {
            origin: Url::parse(&format!("http://{address}")).unwrap(),
            task,
        }
    }

    fn finish(self) {
        self.task.join().unwrap();
    }
}

fn start(root: &Path, vendor: &Vendor) -> (Core, FakeHandle, Box<dyn IpcStream>) {
    let (platform, machine) = platform(FakeConfig::new(root)).unwrap();
    serve(platform, machine, vendor)
}

fn serve(
    platform: Platform,
    machine: FakeHandle,
    vendor: &Vendor,
) -> (Core, FakeHandle, Box<dyn IpcStream>) {
    serve_with_cleanup_delays(platform, machine, vendor, None)
}

fn serve_with_cleanup_delays(
    platform: Platform,
    machine: FakeHandle,
    vendor: &Vendor,
    delays: Option<[Duration; 4]>,
) -> (Core, FakeHandle, Box<dyn IpcStream>) {
    let address = vendor.origin.clone();
    let core = Core::start_with(platform, machine.another_instance(), move |platform| {
        run_with_account_key_vendor(platform, address, delays)
    });
    let mut stream = core.connect();
    let mut hello = hello();
    hello["features"] = json!(["accounts", "account_model_catalog"]);
    core.write(&mut *stream, &hello);
    assert_eq!(core.read(&mut *stream)["t"], "welcome");
    core.wait_initialized(&mut *stream);
    (core, machine, stream)
}

fn write(core: &Core, stream: &mut dyn IpcStream, op: &str, op_id: Uuid, args: Value) -> Value {
    core.write(
        stream,
        &json!({"t": "req", "id": 2, "op": op, "op_id": op_id, "args": args}),
    );
    core.read(stream)
}

fn add(core: &Core, stream: &mut dyn IpcStream, stand_in: &str) -> (Uuid, Value) {
    let op_id = Uuid::now_v7();
    let added = write(
        core,
        stream,
        "account.key_add",
        op_id,
        json!({"client": "claude_code", "key": stand_in}),
    );
    assert_eq!(added["ok"], true);
    assert_eq!(added["result"]["payer"], "key");
    assert_eq!(added["result"]["account"]["key"]["state"], "stored");
    assert_eq!(added["result"]["account"]["payer_ref"], "b1c9");
    assert_eq!(added["result"]["models"][0]["id"], "test-model");
    assert!(
        !added.to_string().contains(stand_in),
        "key in account reply"
    );
    (op_id, added["result"]["account"]["id"].clone())
}

fn synthetic_key() -> String {
    format!("stand-in-{}", Uuid::now_v7().simple())
}

struct HoldDeletion {
    store: Arc<dyn SecretStore>,
    partial_listing: bool,
    hold_after_write: bool,
    held: Mutex<Option<SecretKey>>,
    wait: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
    reads: AtomicUsize,
}

impl SecretStore for HoldDeletion {
    fn status(&self) -> SecretStoreState {
        self.store.status()
    }

    fn get(
        &self,
        key: &SecretKey,
        interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError> {
        if key.account.starts_with("account-key:") {
            self.reads.fetch_add(1, Ordering::Relaxed);
        }
        self.store.get(key, interaction)
    }

    fn set(
        &self,
        key: &SecretKey,
        label: &str,
        value: &SecretValue,
        interaction: Interaction,
    ) -> Result<(), PlatformError> {
        self.store.set(key, label, value, interaction)?;
        if self.hold_after_write && key.account.starts_with("account-key:") {
            *self.held.lock().unwrap() = Some(key.clone());
        }
        Ok(())
    }

    fn delete(&self, key: &SecretKey, interaction: Interaction) -> Result<bool, PlatformError> {
        if self.held.lock().unwrap().as_ref() == Some(key) {
            if let Some((entered, release)) = &self.wait {
                entered.send(()).unwrap();
                let _ = release.lock().unwrap().recv_timeout(Duration::from_secs(4));
            }
            return Err(PlatformError::SecretStore {
                state: SecretStoreState::Locked,
            });
        }
        self.store.delete(key, interaction)
    }

    fn list(&self, interaction: Interaction) -> Result<SecretList, PlatformError> {
        let mut list = self.store.list(interaction)?;
        list.partial |= self.partial_listing && interaction == Interaction::Allowed;
        Ok(list)
    }
}

struct PromptedDeletion {
    store: Arc<dyn SecretStore>,
    previous: Mutex<Option<SecretKey>>,
    accept: AtomicBool,
    prompts: AtomicUsize,
    passive: AtomicUsize,
    unlocked: AtomicBool,
}

impl SecretStore for PromptedDeletion {
    fn status(&self) -> SecretStoreState {
        self.store.status()
    }

    fn get(
        &self,
        key: &SecretKey,
        interaction: Interaction,
    ) -> Result<Option<SecretValue>, PlatformError> {
        self.store.get(key, interaction)
    }

    fn set(
        &self,
        key: &SecretKey,
        label: &str,
        value: &SecretValue,
        interaction: Interaction,
    ) -> Result<(), PlatformError> {
        self.store.set(key, label, value, interaction)
    }

    fn delete(&self, key: &SecretKey, interaction: Interaction) -> Result<bool, PlatformError> {
        if self.previous.lock().unwrap().as_ref() != Some(key) {
            return self.store.delete(key, interaction);
        }
        if interaction == Interaction::Allowed {
            self.prompts.fetch_add(1, Ordering::Relaxed);
            if self.accept.load(Ordering::Relaxed) {
                return self.store.delete(key, interaction);
            }
        } else {
            self.passive.fetch_add(1, Ordering::Relaxed);
            if self.unlocked.load(Ordering::Relaxed) {
                return self.store.delete(key, interaction);
            }
        }
        Err(PlatformError::SecretStore {
            state: SecretStoreState::Locked,
        })
    }

    fn list(&self, interaction: Interaction) -> Result<SecretList, PlatformError> {
        self.store.list(interaction)
    }
}

fn replacement_with_retirement_prompt(dismiss_first: bool, cleanup_by_id: bool) {
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![(&old, 200), (&replacement, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let store = Arc::new(PromptedDeletion {
        store: platform.secrets.clone(),
        previous: Mutex::new(None),
        accept: AtomicBool::new(!dismiss_first),
        prompts: AtomicUsize::new(0),
        passive: AtomicUsize::new(0),
        unlocked: AtomicBool::new(false),
    });
    platform.secrets = store.clone();
    let (mut core, _, mut stream) = serve(platform, machine, &vendor);
    let (added, id) = add(&core, &mut *stream, &old);
    let previous = SecretKey {
        account: format!("account-key:{}:{added}", id.as_str().unwrap()),
    };
    *store.previous.lock().unwrap() = Some(previous.clone());
    let op_id = Uuid::now_v7();
    let args = json!({"account_id": id, "key": replacement});
    let first = write(
        &core,
        &mut *stream,
        "account.key_replace",
        op_id,
        args.clone(),
    );
    let done = if dismiss_first {
        assert_eq!(first["error"]["details"]["reason"], "store_locked");
        let receipt = core.request(&mut *stream, 3, "operation.get", json!({"op_id": op_id}));
        let operation = &receipt["result"]["operation"];
        assert_eq!(operation["state"], "running");
        assert_eq!(operation["phase"], "retiring_previous_key_store_locked");
        assert!(
            store
                .get(&previous, Interaction::NotAllowed)
                .unwrap()
                .is_some()
        );
        store.accept.store(true, Ordering::Relaxed);
        if cleanup_by_id {
            let result = core.request(
                &mut *stream,
                4,
                "account.key_cleanup",
                json!({"op_id": op_id}),
            );
            let receipt = core.request(&mut *stream, 5, "operation.get", json!({"op_id": op_id}));
            assert_eq!(receipt["result"]["operation"]["state"], "succeeded");
            let selected = SecretKey {
                account: format!("account-key:{}:{op_id}", id.as_str().unwrap()),
            };
            assert!(
                store
                    .get(&selected, Interaction::NotAllowed)
                    .unwrap()
                    .is_some()
            );
            result
        } else {
            write(&core, &mut *stream, "account.key_replace", op_id, args)
        }
    } else {
        first
    };
    assert_eq!(
        done["ok"], true,
        "owner replacement must be able to prompt for retirement"
    );
    assert_eq!(
        store.prompts.load(Ordering::Relaxed),
        if dismiss_first { 2 } else { 1 }
    );
    assert!(
        store
            .get(&previous, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn replacement_allows_the_system_to_prompt_for_retirement() {
    replacement_with_retirement_prompt(false, false);
}

#[test]
fn repeating_a_replacement_can_finish_the_declined_retirement() {
    replacement_with_retirement_prompt(true, false);
}

#[test]
fn a_pressed_cleanup_retires_the_old_key_using_only_the_operation_id() {
    replacement_with_retirement_prompt(true, true);
}

#[test]
fn replacement_does_not_succeed_until_the_previous_entry_is_deleted() {
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![(&old, 200), (&replacement, 200), (&replacement, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let store = Arc::new(HoldDeletion {
        store: platform.secrets.clone(),
        partial_listing: false,
        hold_after_write: false,
        held: Mutex::new(None),
        wait: None,
        reads: AtomicUsize::new(0),
    });
    platform.secrets = store.clone();
    let (mut core, _, mut stream) = serve(platform, machine, &vendor);
    let (added, id) = add(&core, &mut *stream, &old);
    let previous = SecretKey {
        account: format!("account-key:{}:{added}", id.as_str().unwrap()),
    };
    *store.held.lock().unwrap() = Some(previous.clone());

    let operation = Uuid::now_v7();
    let pending = write(
        &core,
        &mut *stream,
        "account.key_replace",
        operation,
        json!({"account_id": id, "key": replacement}),
    );
    assert_eq!(pending["error"]["code"], "op_in_progress");
    assert_eq!(pending["error"]["admitted"], false);
    let receipt = core.request(
        &mut *stream,
        3,
        "operation.get",
        json!({"op_id": operation}),
    );
    assert_eq!(receipt["ok"], true);
    assert_eq!(receipt["result"]["operation"]["state"], "running");
    let checked = core.request(
        &mut *stream,
        4,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(checked["result"]["payer"], "key");

    *store.held.lock().unwrap() = None;
    let deadline = Instant::now() + Duration::from_secs(8);
    let completed = loop {
        let reply = core.request(
            &mut *stream,
            5,
            "operation.get",
            json!({"op_id": operation}),
        );
        let outcome = &reply["result"]["operation"];
        if outcome["state"] == "succeeded" {
            break outcome["result"].clone();
        }
        assert_eq!(outcome["state"], "running");
        assert!(Instant::now() < deadline, "key retirement never retried");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(completed["account"]["id"], id);
    assert!(
        store
            .get(&previous, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn startup_finishes_a_pending_key_retirement() {
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![(&old, 200), (&replacement, 200), (&replacement, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let held = Arc::new(HoldDeletion {
        store: platform.secrets.clone(),
        partial_listing: false,
        hold_after_write: false,
        held: Mutex::new(None),
        wait: None,
        reads: AtomicUsize::new(0),
    });
    platform.secrets = held.clone();
    let (mut core, machine, mut stream) = serve(platform, machine, &vendor);
    let (first, id) = add(&core, &mut *stream, &old);
    let previous = SecretKey {
        account: format!("account-key:{}:{first}", id.as_str().unwrap()),
    };
    *held.held.lock().unwrap() = Some(previous.clone());
    let op = Uuid::now_v7();
    let pending = write(
        &core,
        &mut *stream,
        "account.key_replace",
        op,
        json!({"account_id": id, "key": replacement}),
    );
    assert_eq!(pending["error"]["code"], "op_in_progress");
    assert_eq!(pending["error"]["admitted"], false);
    core.stop(&mut *stream);
    drop(core);
    assert!(
        held.get(&previous, Interaction::NotAllowed)
            .unwrap()
            .is_some()
    );

    let (mut restarted, machine, mut stream) = serve(machine.another_instance(), machine, &vendor);
    let receipt = restarted.request(&mut *stream, 3, "operation.get", json!({"op_id": op}));
    assert_eq!(receipt["result"]["operation"]["state"], "succeeded");
    assert!(
        machine
            .another_instance()
            .secrets
            .get(&previous, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    let checked = restarted.request(
        &mut *stream,
        4,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(checked["result"]["payer"], "key");
    assert_eq!(machine.prompts_shown(), 0);
    restarted.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn cleanup_keeps_retrying_after_the_first_three_delays_without_an_unlock_prompt() {
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![(&old, 200), (&replacement, 200), (&replacement, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let held = Arc::new(PromptedDeletion {
        store: platform.secrets.clone(),
        previous: Mutex::new(None),
        accept: AtomicBool::new(false),
        prompts: AtomicUsize::new(0),
        passive: AtomicUsize::new(0),
        unlocked: AtomicBool::new(false),
    });
    platform.secrets = held.clone();
    let (mut core, machine, mut stream) = serve(platform, machine, &vendor);
    let (first, id) = add(&core, &mut *stream, &old);
    let previous = SecretKey {
        account: format!("account-key:{}:{first}", id.as_str().unwrap()),
    };
    *held.previous.lock().unwrap() = Some(previous.clone());
    let op = Uuid::now_v7();
    let pending = write(
        &core,
        &mut *stream,
        "account.key_replace",
        op,
        json!({"account_id": id, "key": replacement}),
    );
    assert_eq!(pending["error"]["code"], "op_in_progress");
    core.stop(&mut *stream);
    drop(core);

    let mut platform = machine.another_instance();
    platform.secrets = held.clone();
    let first_prompt_count = held.prompts.load(Ordering::Relaxed);
    let previous_passive_count = held.passive.load(Ordering::Relaxed);
    let delays = [80, 80, 80, 150].map(Duration::from_millis);
    let (mut core, _, mut stream) =
        serve_with_cleanup_delays(platform, machine, &vendor, Some(delays));
    let list = core.request(&mut *stream, 3, "account.list", json!({}));
    let key = &list["result"]["accounts"][0]["key"];
    assert_eq!(
        key["cleanup_pending"], true,
        "account list must show pending key cleanup"
    );
    assert_eq!(key["cleanup_op_id"], json!(op));
    let check = core.request(
        &mut *stream,
        4,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(check["result"]["payer"], "key");
    assert_eq!(check["result"]["key"]["cleanup_pending"], true);
    let after_check_prompts = held.prompts.load(Ordering::Relaxed);
    assert_eq!(after_check_prompts, first_prompt_count + 1);

    let deadline = Instant::now() + Duration::from_secs(8);
    while held.passive.load(Ordering::Relaxed) < previous_passive_count + 4 {
        assert!(
            Instant::now() < deadline,
            "the initial passive retries did not run"
        );
        thread::sleep(Duration::from_millis(10));
    }
    held.unlocked.store(true, Ordering::Relaxed);
    loop {
        let listed = core.request(&mut *stream, 5, "account.list", json!({}));
        let key = &listed["result"]["accounts"][0]["key"];
        if key["cleanup_pending"].is_null() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the later passive retry never removed the old key"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(after_check_prompts, held.prompts.load(Ordering::Relaxed));
    assert!(
        held.get(&previous, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    let selected = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    assert!(
        held.get(&selected, Interaction::NotAllowed)
            .unwrap()
            .is_some()
    );
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_failed_key_add_keeps_the_receipt_open_until_the_locked_entry_is_deleted() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::start(vec![(&stand_in, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let held = Arc::new(HoldDeletion {
        store: platform.secrets.clone(),
        partial_listing: false,
        hold_after_write: true,
        held: Mutex::new(None),
        wait: None,
        reads: AtomicUsize::new(0),
    });
    platform.secrets = held.clone();
    let (mut core, machine, mut stream) = serve(platform, machine, &vendor);
    let database = core.client.paths.dirs().state.join("ade.sqlite3");
    let db = rusqlite::Connection::open(database).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fixture_save_failure BEFORE INSERT ON accounts
         BEGIN SELECT RAISE(ABORT, 'fixture account save failure'); END;",
    )
    .unwrap();
    drop(db);

    let op = Uuid::now_v7();
    let added = write(
        &core,
        &mut *stream,
        "account.key_add",
        op,
        json!({"client": "claude_code", "key": stand_in}),
    );
    assert_eq!(added["ok"], false);
    let receipt = core.request(&mut *stream, 3, "operation.get", json!({"op_id": op}));
    assert_eq!(
        receipt["result"]["operation"]["state"], "running",
        "the failed add must stay running while its written key cannot be deleted"
    );
    let listed = core.request(&mut *stream, 4, "account.list", json!({}));
    assert_eq!(listed["result"]["accounts"], json!([]));
    assert_eq!(
        listed["result"]["pending_key_adds"],
        json!([{"op_id": op, "vendor": "anthropic"}])
    );
    let entry = held
        .held
        .lock()
        .unwrap()
        .clone()
        .expect("the key was written");
    assert!(held.get(&entry, Interaction::NotAllowed).unwrap().is_some());

    *held.held.lock().unwrap() = None;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let receipt = core.request(&mut *stream, 5, "operation.get", json!({"op_id": op}));
        let operation = &receipt["result"]["operation"];
        if operation["state"] == "failed" {
            assert_eq!(operation["error"]["code"], "interrupted");
            break;
        }
        assert_eq!(operation["state"], "running");
        assert!(
            Instant::now() < deadline,
            "the failed add's key was never deleted"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(held.get(&entry, Interaction::NotAllowed).unwrap().is_none());
    let listed = core.request(&mut *stream, 6, "account.list", json!({}));
    assert!(listed["result"]["pending_key_adds"].is_null());
    assert_eq!(machine.prompts_shown(), 0);
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn startup_removes_a_stage_written_before_the_replacement_commit() {
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let vendor = Vendor::start(vec![(&old, 200), (&old, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let (first, id) = add(&core, &mut *stream, &old);
    let database = core.client.paths.dirs().state.join("ade.sqlite3");
    core.stop(&mut *stream);
    drop(core);

    // Recreate the persisted state immediately after the staged write, before selecting it.
    let op = Uuid::now_v7();
    let db = rusqlite::Connection::open(database).unwrap();
    db.execute(
        "INSERT INTO operations (op_id, op, args_hash, target_kind, target_id, scope,
            principal, state, trees, core_instance, created_at, updated_at)
         SELECT ?1, 'account.key_replace', args_hash, target_kind, target_id, scope,
            principal, 'running', trees, core_instance, created_at, updated_at
         FROM operations WHERE op_id = ?2",
        [op.to_string(), first.to_string()],
    )
    .unwrap();
    drop(db);
    let staged = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    let secrets = machine.another_instance().secrets;
    secrets
        .set(
            &staged,
            "Stand-in stage",
            &SecretValue::new(synthetic_key().into_bytes()).unwrap(),
            Interaction::NotAllowed,
        )
        .unwrap();

    machine.lock_secrets(true);
    let (mut blocked, machine, mut stream) = serve(machine.another_instance(), machine, &vendor);
    let receipt = blocked.request(&mut *stream, 3, "operation.get", json!({"op_id": op}));
    assert_eq!(
        receipt["result"]["operation"]["state"], "running",
        "an interrupted key replacement must stay running while its staged slot cannot be removed"
    );
    assert_eq!(machine.prompts_shown(), 0);
    blocked.stop(&mut *stream);
    drop(blocked);
    machine.lock_secrets(false);
    assert!(
        secrets
            .get(&staged, Interaction::NotAllowed)
            .unwrap()
            .is_some()
    );

    let (mut restarted, _, mut stream) = serve(machine.another_instance(), machine, &vendor);
    let receipt = restarted.request(&mut *stream, 3, "operation.get", json!({"op_id": op}));
    assert_eq!(receipt["result"]["operation"]["state"], "failed");
    assert_eq!(
        receipt["result"]["operation"]["error"]["code"],
        "interrupted"
    );
    assert!(
        secrets
            .get(&staged, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    let checked = restarted.request(
        &mut *stream,
        4,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(checked["result"]["payer"], "key");
    restarted.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn startup_removes_the_slot_and_home_of_an_interrupted_key_add() {
    interrupted_key_add(false);
}

#[test]
fn the_owner_can_clean_up_an_interrupted_add_from_its_operation_id() {
    interrupted_key_add(true);
}

fn interrupted_key_add(press: bool) {
    let root = tempfile::tempdir().unwrap();
    let original = synthetic_key();
    let vendor = Vendor::start(vec![(&original, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let (first, existing) = add(&core, &mut *stream, &original);
    let paths = core.client.paths.dirs();
    let id = Uuid::now_v7().to_string();
    let homes = paths
        .data
        .join("accounts")
        .join(AccountClient::ClaudeCode.slug());
    let home = homes.join(&id);
    let database = paths.state.join("ade.sqlite3");
    core.stop(&mut *stream);
    drop(core);

    // A crash left the admitted ADD, its home and its key before writing the account row.
    let op = Uuid::now_v7();
    let db = rusqlite::Connection::open(database).unwrap();
    db.execute(
        "INSERT INTO operations (op_id, op, args_hash, target_kind, target_id, scope,
            principal, state, trees, core_instance, created_at, updated_at)
         SELECT ?1, op, args_hash, target_kind, ?2, scope,
            principal, 'running', trees, core_instance, created_at, updated_at
         FROM operations WHERE op_id = ?3",
        [op.to_string(), id.clone(), first.to_string()],
    )
    .unwrap();
    drop(db);
    fs::create_dir(&home).unwrap();
    fs::write(home.join("settings.json"), "{}").unwrap();
    let staged = SecretKey {
        account: format!("account-key:{id}:{op}"),
    };
    let secrets = machine.another_instance().secrets;
    secrets
        .set(
            &staged,
            "Stand-in stage",
            &SecretValue::new(synthetic_key().into_bytes()).unwrap(),
            Interaction::NotAllowed,
        )
        .unwrap();

    if press {
        machine.set_faults(|faults| faults.secrets.prompt = PromptAnswer::Dismiss);
        machine.lock_secrets(true);
    }
    let (mut restarted, machine, mut stream) = serve(machine.another_instance(), machine, &vendor);
    if press {
        let listed = restarted.request(&mut *stream, 3, "account.list", json!({}));
        assert_eq!(listed["result"]["accounts"].as_array().unwrap().len(), 1);
        assert_eq!(
            listed["result"]["pending_key_adds"],
            json!([{"op_id": op, "vendor": "anthropic"}])
        );
        assert!(!listed.to_string().contains(&id));
        assert_eq!(machine.prompts_shown(), 0);
        let locked =
            restarted.request(&mut *stream, 4, "account.key_cleanup", json!({"op_id": op}));
        assert_eq!(locked["error"]["details"]["reason"], "store_locked");
        assert_eq!(machine.prompts_shown(), 1);
        machine.lock_secrets(false);
        let cleaned =
            restarted.request(&mut *stream, 5, "account.key_cleanup", json!({"op_id": op}));
        assert_eq!(cleaned["ok"], true);
        let listed = restarted.request(&mut *stream, 6, "account.list", json!({}));
        assert!(listed["result"]["pending_key_adds"].is_null());
    }
    let receipt = restarted.request(&mut *stream, 3, "operation.get", json!({"op_id": op}));
    assert_eq!(receipt["result"]["operation"]["state"], "failed");
    assert_eq!(
        receipt["result"]["operation"]["error"]["code"],
        "interrupted"
    );
    assert!(
        secrets
            .get(&staged, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    assert!(
        !home.exists(),
        "the interrupted key add must remove its staged home"
    );
    assert!(homes.join(existing.as_str().unwrap()).is_dir());
    restarted.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn startup_cleans_a_known_leftover_and_keeps_an_unrecorded_entry() {
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![(&old, 200), (&replacement, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let (first, id) = add(&core, &mut *stream, &old);
    let op = Uuid::now_v7();
    let replaced = write(
        &core,
        &mut *stream,
        "account.key_replace",
        op,
        json!({"account_id": id, "key": replacement}),
    );
    assert_eq!(replaced["ok"], true);
    core.stop(&mut *stream);
    drop(core);

    let id = id.as_str().unwrap();
    let leftover = SecretKey {
        account: format!("account-key:{id}:{first}"),
    };
    let selected = SecretKey {
        account: format!("account-key:{id}:{op}"),
    };
    let unknown = SecretKey {
        account: format!("account-key:{id}:{}", Uuid::now_v7()),
    };
    let secrets = machine.another_instance().secrets;
    for (entry, value) in [(&leftover, old), (&unknown, synthetic_key())] {
        secrets
            .set(
                entry,
                "Stand-in stage",
                &SecretValue::new(value.into_bytes()).unwrap(),
                Interaction::NotAllowed,
            )
            .unwrap();
    }
    let (mut restarted, _, mut stream) = serve(machine.another_instance(), machine, &vendor);
    assert!(
        secrets
            .get(&leftover, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    assert!(
        secrets
            .get(&unknown, Interaction::NotAllowed)
            .unwrap()
            .is_some()
    );
    assert!(
        secrets
            .get(&selected, Interaction::NotAllowed)
            .unwrap()
            .is_some()
    );
    restarted.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_waiting_key_store_leaves_the_project_list_available() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::start(vec![(&stand_in, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let (entered, waiting) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let store = Arc::new(HoldDeletion {
        store: platform.secrets.clone(),
        partial_listing: false,
        hold_after_write: false,
        held: Mutex::new(None),
        wait: Some((entered, Mutex::new(release))),
        reads: AtomicUsize::new(0),
    });
    platform.secrets = store.clone();
    let (mut core, _, mut removing) = serve(platform, machine, &vendor);
    let (op, id) = add(&core, &mut *removing, &stand_in);
    *store.held.lock().unwrap() = Some(SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    });
    let mut reading = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["projects"]);
    core.write(&mut *reading, &greeting);
    assert_eq!(core.read(&mut *reading)["t"], "welcome");

    core.write(
        &mut *removing,
        &json!({"t": "req", "id": 2, "op": "account.key_remove",
            "op_id": Uuid::now_v7(), "args": {"account_id": id}}),
    );
    waiting.recv_timeout(Duration::from_secs(3)).unwrap();
    let started = Instant::now();
    let listed = core.request(&mut *reading, 3, "project.list", json!({}));
    let elapsed = started.elapsed();
    resume.send(()).unwrap();
    let removed = core.read(&mut *removing);
    core.stop(&mut *removing);
    vendor.finish();
    assert_eq!(listed["ok"], true);
    assert_eq!(removed["error"]["details"]["reason"], "store_locked");
    assert!(
        elapsed < Duration::from_secs(2),
        "project.list waited for the system key store"
    );
}

#[derive(Clone, Default)]
struct WireLog(Arc<Mutex<Vec<u8>>>);

fn traced_wire() -> &'static WireLog {
    static LOG: OnceLock<WireLog> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = WireLog::default();
        let writer = log.clone();
        tracing::subscriber::set_global_default(ade_core::log::subscriber(
            LevelFilter::TRACE,
            move || writer.clone(),
        ))
        .unwrap();
        log
    })
}

impl Write for WireLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn adding_a_key_rejects_a_label_containing_a_key_fragment() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = format!("{}{}{}", synthetic_key(), synthetic_key(), synthetic_key());
    let vendor = Vendor::start(vec![]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let labels = [
        stand_in[..80].to_owned(),
        format!("Work {}", &stand_in[..8]),
        stand_in[16..36].to_owned(),
    ];
    for label in &labels {
        let denied = write(
            &core,
            &mut *stream,
            "account.key_add",
            Uuid::now_v7(),
            json!({"client": "claude_code", "label": label, "key": stand_in}),
        );
        assert_eq!(denied["error"]["details"]["reason"], "key_in_label");
        assert!(
            !denied.to_string().contains(label),
            "the refusal must omit the label"
        );
    }
    let list = core.request(
        &mut *stream,
        3,
        "account.list",
        json!({"client": "claude_code"}),
    );
    assert!(list["result"]["accounts"].as_array().unwrap().is_empty());
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_declined_key_check_recovers_on_restart_without_changing_the_last_vendor_reading() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::openai(vec![(&stand_in, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let added = write(
        &core,
        &mut *stream,
        "account.key_add",
        Uuid::now_v7(),
        json!({"client": "codex", "key": stand_in}),
    );
    let original = &added["result"]["account"];
    assert_eq!(original["payer_ref"], "a2d8");
    let id = &original["id"];
    machine.set_faults(|faults| faults.secrets.prompt = PromptAnswer::Dismiss);
    machine.lock_secrets(true);
    let refused = core.request(
        &mut *stream,
        3,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(refused["error"]["details"]["reason"], "store_locked");
    let locked = core.request(&mut *stream, 4, "account.list", json!({"client": "codex"}));
    assert_eq!(locked["result"]["accounts"][0]["key"]["state"], "locked");
    core.stop(&mut *stream);
    drop(core);
    machine.lock_secrets(false);
    let (mut core, _, mut stream) = serve(machine.another_instance(), machine, &vendor);
    let listed = core.request(&mut *stream, 3, "account.list", json!({"client": "codex"}));
    let recovered = &listed["result"]["accounts"][0];
    assert_eq!(
        recovered["key"], original["key"],
        "unlocking must recover the saved vendor reading"
    );
    assert_eq!(recovered["payer_ref"], original["payer_ref"]);
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_cancelled_save_leaves_no_submitted_key_and_the_previous_key_still_works() {
    let log = traced_wire();
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let new_account = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![
        (&new_account, 200),
        (&old, 200),
        (&replacement, 200),
        (&old, 200),
    ]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    machine.set_faults(|faults| faults.secrets.prompt = PromptAnswer::Dismiss);
    machine.lock_secrets(true);
    let refused_add = write(
        &core,
        &mut *stream,
        "account.key_add",
        Uuid::now_v7(),
        json!({"client": "claude_code", "key": new_account}),
    );
    assert_eq!(refused_add["error"]["details"]["reason"], "store_locked");
    machine.lock_secrets(false);
    let vault = machine.another_instance().secrets;
    let owned_entries = || {
        vault
            .list(Interaction::NotAllowed)
            .unwrap()
            .keys
            .into_iter()
            .filter(|name| name.account.starts_with("account-key:"))
            .collect::<Vec<_>>()
    };
    assert!(owned_entries().is_empty());
    let listed = core.request(
        &mut *stream,
        3,
        "account.list",
        json!({"client": "claude_code"}),
    );
    assert!(listed["result"]["accounts"].as_array().unwrap().is_empty());

    let (old_op, id) = add(&core, &mut *stream, &old);
    machine.lock_secrets(true);
    let refused_replace = write(
        &core,
        &mut *stream,
        "account.key_replace",
        Uuid::now_v7(),
        json!({"account_id": id, "key": replacement}),
    );
    assert_eq!(
        refused_replace["error"]["details"]["reason"],
        "store_locked"
    );
    machine.lock_secrets(false);
    let name = SecretKey {
        account: format!("account-key:{}:{old_op}", id.as_str().unwrap()),
    };
    assert_eq!(owned_entries(), [name]);
    let checked = core.request(
        &mut *stream,
        4,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(
        checked["result"]["key"]["state"], "stored",
        "the original key must still check"
    );
    let database = core.client.paths.dirs().state.join("ade.sqlite3");
    core.stop(&mut *stream);
    vendor.finish();

    let captured = log.0.lock().unwrap();
    let saved = fs::read(database).unwrap();
    for unsaved in [&new_account, &replacement] {
        for bytes in [captured.as_slice(), saved.as_slice()] {
            assert!(
                !bytes
                    .windows(unsaved.len())
                    .any(|part| part == unsaved.as_bytes()),
                "the cancelled save left the submitted key in a log or the store"
            );
        }
    }
    let log = String::from_utf8_lossy(&captured);
    assert!(log.contains("account.key_add") && log.contains("account.key_replace"));
}

#[test]
fn a_cancelled_delete_keeps_the_account_and_its_key() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::start(vec![(&stand_in, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let (op, id) = add(&core, &mut *stream, &stand_in);
    machine.set_faults(|faults| faults.secrets.prompt = PromptAnswer::Dismiss);
    machine.lock_secrets(true);
    for operation in ["account.key_remove", "account.remove"] {
        let refused = write(
            &core,
            &mut *stream,
            operation,
            Uuid::now_v7(),
            json!({"account_id": id}),
        );
        assert_eq!(refused["error"]["details"]["reason"], "store_locked");
        let list = core.request(
            &mut *stream,
            3,
            "account.list",
            json!({"client": "claude_code"}),
        );
        assert_eq!(
            list["result"]["accounts"][0]["id"], id,
            "a cancelled deletion must keep the account"
        );
    }
    machine.lock_secrets(false);
    let slot = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    assert!(
        machine
            .another_instance()
            .secrets
            .get(&slot, Interaction::NotAllowed)
            .unwrap()
            .is_some()
    );
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_partial_listing_refuses_deletion_and_keeps_the_selected_key() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::start(vec![(&stand_in, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let store = Arc::new(HoldDeletion {
        store: platform.secrets.clone(),
        partial_listing: true,
        hold_after_write: false,
        held: Mutex::new(None),
        wait: None,
        reads: AtomicUsize::new(0),
    });
    platform.secrets = store.clone();
    let (mut core, _, mut stream) = serve(platform, machine, &vendor);
    let (op, id) = add(&core, &mut *stream, &stand_in);
    let slot = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    let database = core.client.paths.dirs().state.join("ade.sqlite3");
    let db = rusqlite::Connection::open(database).unwrap();
    for operation in ["account.key_remove", "account.remove"] {
        let refused = write(
            &core,
            &mut *stream,
            operation,
            Uuid::now_v7(),
            json!({"account_id": id}),
        );
        assert!(
            store
                .get(&slot, Interaction::NotAllowed)
                .unwrap()
                .is_some_and(|key| key.expose() == stand_in.as_bytes()),
            "a partial listing must leave the selected key in the store"
        );
        assert_eq!(refused["error"]["details"]["reason"], "store_locked");
        let list = core.request(
            &mut *stream,
            3,
            "account.list",
            json!({"client": "claude_code"}),
        );
        assert_eq!(
            list["result"]["accounts"][0]["id"], id,
            "a partial listing must keep the account"
        );
        let state: String = db.query_row("SELECT json_extract(key_binding, '$.key.state') FROM accounts WHERE id = ?1 AND removed_at IS NULL", [id.as_str().unwrap()], |row| row.get(0)).unwrap();
        assert_eq!(state, "stored");
        assert_eq!(list["result"]["accounts"][0]["key"]["state"], "stored");
    }
    drop(db);
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn deletion_refusal_names_the_first_key_holder_and_counts_the_rest() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::start(vec![(&stand_in, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let (_, id) = add(&core, &mut *stream, &stand_in);
    let database = core.client.paths.dirs().state.join("ade.sqlite3");
    let connection = rusqlite::Connection::open(database).unwrap();
    connection
        .execute_batch(
            "INSERT INTO projects
               (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
             VALUES ('p','project','Project','/fixture/project','/fixture/project',
                     '12:1','/fixture/project/.git','12:2','ok',1,1);
             INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
             VALUES ('r','p','worker','Worker','claude_code','running',1,1);
             INSERT INTO terminals
               (id,project_id,role_id,title_user,cwd,cwd_canonical,shell_program,shell_args,env_names,
                cols,rows,state,generation,position,created_at,updated_at)
             VALUES ('t1','p','r','Agent tab','/fixture/project','/fixture/project','sh','[]','[]',
                     80,24,'running',1,0,1,1),
                    ('t2','p',NULL,'Shell tab','/fixture/project','/fixture/project','sh','[]','[]',
                     80,24,'running',1,1,1,1);",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO terminal_accounts (terminal_id, client, account_id, resolved_by)
             VALUES ('t1','claude_code',?1,'role'),('t2','claude_code',?1,'explicit')",
            [id.as_str().unwrap()],
        )
        .unwrap();
    for operation in ["account.key_remove", "account.remove"] {
        let refused = write(
            &core,
            &mut *stream,
            operation,
            Uuid::now_v7(),
            json!({"account_id": id}),
        );
        assert_eq!(refused["error"]["code"], "account_unusable");
        assert_eq!(
            refused["error"]["details"],
            json!({
                "account_id": id,
                "reason": "key_in_use",
                "holder": {"kind": "role", "name": "Worker", "project": "Project"},
                "other_holders": 1
            }),
            "only the first holder's name and the count belong in the refusal"
        );
    }
    connection
        .execute("UPDATE terminals SET state = 'exited' WHERE id = 't1'", [])
        .unwrap();
    let refused = write(
        &core,
        &mut *stream,
        "account.key_remove",
        Uuid::now_v7(),
        json!({"account_id": id}),
    );
    assert_eq!(
        refused["error"]["details"]["holder"],
        json!({"kind": "terminal", "name": "Shell tab"})
    );
    assert_eq!(refused["error"]["details"]["other_holders"], 0);
    connection
        .execute("UPDATE terminals SET title_user = NULL WHERE id = 't2'", [])
        .unwrap();
    let refused = write(
        &core,
        &mut *stream,
        "account.key_remove",
        Uuid::now_v7(),
        json!({"account_id": id}),
    );
    assert_eq!(refused["error"]["details"]["reason"], "key_in_use");
    assert_eq!(
        refused["error"]["details"]["holder"],
        serde_json::Value::Null
    );
    drop(connection);
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_locked_store_is_asked_once_on_startup_for_all_owned_keys() {
    let root = tempfile::tempdir().unwrap();
    let first = synthetic_key();
    let second = synthetic_key();
    let vendor = Vendor::start(vec![(&first, 200), (&second, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let _ = add(&core, &mut *stream, &first);
    let (_, id) = add(&core, &mut *stream, &second);
    core.stop(&mut *stream);
    drop(core);
    machine.lock_secrets(true);
    let mut platform = machine.another_instance();
    let store = Arc::new(HoldDeletion {
        store: platform.secrets.clone(),
        partial_listing: false,
        hold_after_write: false,
        held: Mutex::new(None),
        wait: None,
        reads: AtomicUsize::new(0),
    });
    platform.secrets = store.clone();
    let (mut restarted, machine, mut stream) = serve(platform, machine, &vendor);
    let listed = restarted.request(
        &mut *stream,
        3,
        "account.list",
        json!({"client": "claude_code"}),
    );
    let accounts = listed["result"]["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 2);
    assert!(
        accounts
            .iter()
            .all(|account| account["key"]["state"] == "locked")
    );
    assert_eq!(
        store.reads.load(Ordering::Relaxed),
        1,
        "startup must stop on the first locked key"
    );
    let start = restarted.request(
        &mut *stream,
        4,
        "account.resolve",
        json!({"client": "claude_code", "account_id": id}),
    );
    assert_eq!(start["error"]["details"]["reason"], "key_locked");
    assert_eq!(
        machine.prompts_shown(),
        0,
        "no key check for startup or resolution may prompt"
    );
    restarted.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn removing_an_account_deletes_its_selected_and_staged_entries() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::start(vec![(&key, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let (_, id) = add(&core, &mut *stream, &key);
    let store = machine.another_instance().secrets;
    let prefix = format!("account-key:{}:", id.as_str().unwrap());
    let staged = SecretKey {
        account: format!("{prefix}{}", Uuid::now_v7()),
    };
    let staging_key = SecretValue::new(synthetic_key().into_bytes()).unwrap();
    store
        .set(&staged, "Stand-in", &staging_key, Interaction::NotAllowed)
        .unwrap();
    let removed = write(
        &core,
        &mut *stream,
        "account.remove",
        Uuid::now_v7(),
        json!({"account_id": id}),
    );
    assert_eq!(removed["result"]["account_id"], id);
    assert!(
        !store
            .list(Interaction::NotAllowed)
            .unwrap()
            .keys
            .iter()
            .any(|entry| entry.account.starts_with(&prefix))
    );
    core.stop(&mut *stream);
    vendor.finish();
}

fn database_before_spending(root: &Path, version: i64) -> PathBuf {
    let empty_vendor = Vendor::start(Vec::new());
    let (mut original, _, mut stream) = start(root, &empty_vendor);
    let database = original.client.paths.dirs().state.join("ade.sqlite3");
    original.stop(&mut *stream);
    drop(original);
    empty_vendor.finish();

    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "DROP TABLE spending_charges;
                 DROP TABLE spending_holds;
                 DROP TABLE account_spending;",
            )
            .unwrap();
        if version < 44 {
            connection
                .execute_batch("ALTER TABLE accounts DROP COLUMN key_binding;")
                .unwrap();
        }
        connection
            .pragma_update(None, "user_version", version)
            .unwrap();
    }
    database
}

fn migrated_key_database(from: i64, steps: &[(i64, i64)]) {
    let root = tempfile::tempdir().unwrap();
    let database = database_before_spending(root.path(), from);

    let key = synthetic_key();
    let vendor = Vendor::start(vec![(&key, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let _ = add(&core, &mut *stream, &key);
    core.stop(&mut *stream);
    vendor.finish();

    let connection = rusqlite::Connection::open(&database).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 45);
    let bindings: i64 = connection
        .query_row(
            "SELECT count(*) FROM accounts WHERE key_binding IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bindings, 1);
    let policies: i64 = connection
        .query_row("SELECT count(*) FROM account_spending", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(policies, 0, "migrating and adding a key grant no consent");

    let mut statement = connection
        .prepare("SELECT path, from_version, to_version FROM backups ORDER BY from_version")
        .unwrap();
    let backups = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?),
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        backups.iter().map(|(_, pair)| *pair).collect::<Vec<_>>(),
        steps
    );
    for (file, (version, _)) in backups {
        let path = database.with_file_name("backups").join(file);
        let backup =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        assert_eq!(
            backup
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            version
        );
        let bindings: i64 = backup
            .query_row(
                "SELECT count(*) FROM pragma_table_info('accounts') WHERE name = 'key_binding'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(bindings, i64::from(version >= 44));
    }
}

#[test]
fn migration_45_allows_key_add_after_a_version_42_store() {
    migrated_key_database(42, &[(42, 43), (43, 44), (44, 45)]);
}

#[test]
fn migration_45_allows_key_add_after_a_version_43_store() {
    migrated_key_database(43, &[(43, 44), (44, 45)]);
}

#[test]
fn migration_45_allows_key_add_after_a_version_44_store() {
    migrated_key_database(44, &[(44, 45)]);
}

#[test]
fn a_migrated_store_and_its_backups_and_wal_hold_only_the_key_reference() {
    check_key_storage_after_upgrade(42, &[42, 43, 44]);
    check_key_storage_after_upgrade(43, &[43, 44]);
    check_key_storage_after_upgrade(44, &[44]);
}

fn check_key_storage_after_upgrade(from: i64, backup_versions: &[i64]) {
    let root = tempfile::tempdir().unwrap();
    let database = database_before_spending(root.path(), from);
    let state = database.parent().unwrap();

    let stand_in = synthetic_key();
    let unrelated = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![
        (&stand_in, 200),
        (&unrelated, 200),
        (&replacement, 200),
    ]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let reader = rusqlite::Connection::open(&database).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM accounts;")
        .unwrap();
    let (op, id) = add(&core, &mut *stream, &stand_in);
    let slot = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    assert!(
        machine
            .another_instance()
            .secrets
            .get(&slot, Interaction::NotAllowed)
            .unwrap()
            .is_some(),
        "the selected entry must exist in the key store"
    );
    let connection = rusqlite::Connection::open(&database).unwrap();
    let binding: String = connection
        .query_row(
            "SELECT key_binding FROM accounts WHERE id = ?1",
            [id.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&binding).unwrap()["slot"],
        json!(op)
    );
    let (unrelated_op, unrelated_id) = add(&core, &mut *stream, &unrelated);
    let replaced = write(
        &core,
        &mut *stream,
        "account.key_replace",
        Uuid::now_v7(),
        json!({"account_id": id, "key": replacement}),
    );
    assert_eq!(replaced["ok"], true);
    let unrelated_slot = SecretKey {
        account: format!(
            "account-key:{}:{unrelated_op}",
            unrelated_id.as_str().unwrap()
        ),
    };
    assert!(
        machine
            .another_instance()
            .secrets
            .get(&unrelated_slot, Interaction::NotAllowed)
            .unwrap()
            .is_some_and(|key| key.expose() == unrelated.as_bytes())
    );

    let backups: Vec<_> = fs::read_dir(state.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(backups.len(), backup_versions.len());
    for version in backup_versions {
        let prefix = format!("ade-v{version}-");
        assert!(
            backups.iter().any(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(prefix.as_str()))
            }),
            "the upgrade must create a backup of version {version}"
        );
    }
    let wal = state.join("ade.sqlite3-wal");
    assert!(
        fs::metadata(&wal).unwrap().len() > 32,
        "the WAL must have frames"
    );
    for path in [&database, &wal].into_iter().chain(backups.iter()) {
        let bytes = fs::read(path).unwrap();
        for stand_in in [&stand_in, &replacement, &unrelated] {
            assert!(
                !bytes
                    .windows(stand_in.len())
                    .any(|part| part == stand_in.as_bytes()),
                "stand-in key found in {}",
                path.display()
            );
        }
    }
    drop(connection);
    drop(reader);
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_key_is_checked_stored_and_refused_before_a_limit() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::start(vec![(&key, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let (op, id) = add(&core, &mut *stream, &key);
    let receipt = core.request(&mut *stream, 3, "operation.get", json!({"op_id": op}));
    assert_eq!(receipt["ok"], true);
    assert!(
        !receipt.to_string().contains(&key),
        "key in operation receipt"
    );
    let catalogue = core.request(
        &mut *stream,
        4,
        "account.model_options",
        json!({"client": "claude_code", "account_id": id}),
    );
    assert_eq!(catalogue["result"]["models"][0]["id"], "test-model");
    let refused = core.request(
        &mut *stream,
        5,
        "account.resolve",
        json!({"client": "claude_code", "account_id": id}),
    );
    assert_eq!(refused["error"]["code"], "account_unusable");
    assert_eq!(refused["error"]["details"]["reason"], "key_spending_off");
    let database = core.client.paths.dirs().state.join("ade.sqlite3");
    core.stop(&mut *stream);
    let database = std::fs::read(database).unwrap();
    assert!(
        !database
            .windows(key.len())
            .any(|bytes| bytes == key.as_bytes()),
        "key in the database"
    );
    vendor.finish();
}

#[test]
fn a_vendor_redirect_never_reaches_the_other_address() {
    for (openai, client) in [(false, "claude_code"), (true, "codex")] {
        let root = tempfile::tempdir().unwrap();
        let destination = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        destination.set_nonblocking(true).unwrap();
        let key = synthetic_key();
        let vendor = Vendor::serve(
            openai,
            vec![(&key, 302)],
            Some(destination.local_addr().unwrap()),
        );
        let (mut core, _, mut stream) = start(root.path(), &vendor);
        let response = write(
            &core,
            &mut *stream,
            "account.key_add",
            Uuid::now_v7(),
            json!({"client": client, "key": key}),
        );
        let unseen = destination
            .accept()
            .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock);
        assert!(unseen, "the linked-key check followed a vendor redirect");
        assert_eq!(response["error"]["details"]["reason"], "vendor_silent");
        core.stop(&mut *stream);
        vendor.finish();
    }
}

#[test]
fn a_paired_phone_on_plain_lan_cannot_submit_a_key() {
    use tungstenite::{
        Message, client,
        client::IntoClientRequest,
        http::{HeaderValue, header},
    };

    let root = tempfile::tempdir().unwrap();
    let original = synthetic_key();
    let submitted = synthetic_key();
    let vendor = Vendor::start(vec![(&original, 200)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let (op, id) = add(&core, &mut *stream, &original);
    let address = (0..5)
        .find_map(|attempt| {
            let free = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let address = free.local_addr().unwrap();
            drop(free);
            let status = core.request(
                &mut *stream,
                10 + attempt,
                "lan.configure",
                json!({"enabled": true, "port": address.port()}),
            );
            assert_eq!(status["ok"], true);
            if status["result"]["state"] == "listening" {
                return Some(address);
            }
            assert_eq!(status["result"]["failure"], "port_in_use");
            None
        })
        .expect("the LAN listener should start");
    let code = core.request(&mut *stream, 15, "lan.pairing_code", json!({}));
    let connect = |auth| {
        let bound = Duration::from_secs(4);
        let stream = TcpStream::connect_timeout(&address, bound).unwrap();
        stream.set_read_timeout(Some(bound)).unwrap();
        stream.set_write_timeout(Some(bound)).unwrap();
        let mut request = format!("ws://{address}/core")
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_str(&format!("http://{address}")).unwrap(),
        );
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_static("ade-core.1"),
        );
        let mut socket = client(request, stream)
            .expect("the phone upgraded to WebSocket")
            .0;
        let hello = json!({"t":"hello","protocol":{"versions":[1]},"client":{"name":"phone-fixture","version":"1"},"features":["accounts"],"auth":auth});
        socket
            .send(Message::Text(hello.to_string().into()))
            .unwrap();
        let welcome: Value =
            serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(welcome["t"], "welcome");
        (socket, welcome)
    };
    let (mut pairing, _) = connect(json!({"scheme": "phone-pairing"}));
    pairing.send(Message::Text(json!({"t":"req","id":1,"op":"device.pair","args":{"code":code["result"]["code"],"name":"Fixture phone"}}).to_string().into())).unwrap();
    let paired: Value = serde_json::from_str(pairing.read().unwrap().to_text().unwrap()).unwrap();
    let proof = paired["result"]["token"]
        .as_str()
        .expect("the device paired");
    let (mut phone, welcome) = connect(json!({"scheme":"phone-session","proof":proof}));
    assert_eq!(welcome["principal"]["via"], "phone-session");
    for (request, operation, args) in [
        (
            1,
            "account.key_add",
            json!({"client": "claude_code", "key": submitted}),
        ),
        (
            2,
            "account.key_replace",
            json!({"account_id": id, "key": submitted}),
        ),
    ] {
        phone
            .send(Message::Text(
                json!({"t":"req","id":request,"op":operation,"op_id":Uuid::now_v7(),"args":args})
                    .to_string()
                    .into(),
            ))
            .unwrap();
        let refused: Value =
            serde_json::from_str(phone.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(refused["error"]["details"]["reason"], "insecure_channel");
    }
    let store = machine.another_instance().secrets;
    let selected = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    let entries: Vec<_> = store
        .list(Interaction::NotAllowed)
        .unwrap()
        .keys
        .into_iter()
        .filter(|entry| entry.account.starts_with("account-key:"))
        .collect();
    assert_eq!(entries, [selected]);
    drop((phone, pairing));
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_successful_key_save_leaves_no_key_fragment_in_the_log() {
    let log = traced_wire();
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::start(vec![(&stand_in, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let _ = add(&core, &mut *stream, &stand_in);
    core.stop(&mut *stream);
    vendor.finish();

    let bytes = log.0.lock().unwrap();
    assert!(!bytes.is_empty());
    for fragment in stand_in.as_bytes()[stand_in.len() - 20..].windows(12) {
        assert!(
            !bytes.windows(fragment.len()).any(|part| part == fragment),
            "a key fragment reached the log"
        );
    }
}

#[test]
fn an_openai_key_shows_its_organization_and_cannot_start_without_a_limit() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::openai(vec![(&key, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let added = write(
        &core,
        &mut *stream,
        "account.key_add",
        Uuid::now_v7(),
        json!({"client": "codex", "key": key}),
    );
    assert_eq!(added["ok"], true);
    let account = &added["result"]["account"];
    assert_eq!(account["key"]["state"], "stored");
    assert_eq!(
        account["payer_ref"], "a2d8",
        "OpenAI's payer suffix must come from its organization header"
    );
    assert_eq!(added["result"]["payer"], "key");
    assert!(!added.to_string().contains(&key), "key in account reply");

    let refused = core.request(
        &mut *stream,
        3,
        "account.resolve",
        json!({"client": "codex", "account_id": account["id"]}),
    );
    assert_eq!(refused["error"]["code"], "account_unusable");
    assert_eq!(refused["error"]["details"]["reason"], "key_spending_off");
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn key_model_lists_only_ask_when_refreshed_and_drop_a_revoked_key() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::start(vec![(&key, 200), (&key, 429), (&key, 200), (&key, 401)]);
    let (mut core, machine, mut stream) = start(root.path(), &vendor);
    let (_, id) = add(&core, &mut *stream, &key);
    core.stop(&mut *stream);
    drop(core);
    machine.lock_secrets(true);
    let (mut core, machine, mut stream) = serve(machine.another_instance(), machine, &vendor);
    for (request, operation) in [
        (3, "account.model_options"),
        (4, "account.model_options_refresh"),
    ] {
        let mut args = json!({"client": "claude_code", "account_id": id});
        if request == 4 {
            args["mode"] = json!("if_stale");
        }
        let list = core.request(&mut *stream, request, operation, args);
        assert_eq!(list["result"]["catalog"]["status"], "unavailable");
        assert_eq!(list["result"]["models"], json!([]));
    }
    assert_eq!(machine.prompts_shown(), 0);
    machine.lock_secrets(false);
    let args = json!({"client": "claude_code", "account_id": id, "mode": "force"});
    for request in [5, 6] {
        let list = core.request(
            &mut *stream,
            request,
            "account.model_options_refresh",
            args.clone(),
        );
        assert_eq!(list["result"]["catalog"]["error"], "rate_limited");
        assert_eq!(list["result"]["refresh_throttled"], true);
    }
    let accepted = core.request(
        &mut *stream,
        7,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(accepted["result"]["payer"], "key");
    let list_args = json!({"client": "claude_code", "account_id": id});
    let cached = core.request(&mut *stream, 8, "account.model_options", list_args.clone());
    assert_eq!(cached["result"]["models"][0]["id"], "test-model");
    assert_eq!(cached["result"]["models"].as_array().unwrap().len(), 1);
    assert_eq!(cached["result"]["catalog"]["refreshable"], true);
    assert_eq!(cached["result"]["refresh_throttled"], true);

    let check = core.request(
        &mut *stream,
        9,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(check["error"]["details"]["reason"], "rejected");
    let list = core.request(&mut *stream, 10, "account.model_options", list_args);
    assert_eq!(list["result"]["models"], json!([]));
    assert_eq!(list["result"]["catalog"]["refreshable"], false);
    assert!(
        list["result"].get("refresh_throttled").is_none(),
        "revocation must remove the running core's cached model refresh state"
    );
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_valid_openai_key_reports_the_missing_codex_catalogue() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::openai(vec![(&key, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let added = write(
        &core,
        &mut *stream,
        "account.key_add",
        Uuid::now_v7(),
        json!({"client": "codex", "key": key}),
    );
    assert_eq!(added["result"]["payer"], "key");
    assert_eq!(added["result"]["models_error"], "unsupported");
    let list = core.request(
        &mut *stream,
        3,
        "account.model_options",
        json!({"client": "codex", "account_id": added["result"]["account"]["id"]}),
    );
    assert_eq!(list["result"]["catalog"]["status"], "unavailable");
    assert_eq!(list["result"]["catalog"]["error"], "unsupported");
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn replay_of_a_saved_operation_requires_the_same_key() {
    let root = tempfile::tempdir().unwrap();
    let first = synthetic_key();
    let second = synthetic_key();
    let vendor = Vendor::openai(vec![(&first, 200), (&second, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);

    let add = Uuid::now_v7();
    let added = write(
        &core,
        &mut *stream,
        "account.key_add",
        add,
        json!({"client": "codex", "key": first}),
    );
    assert_eq!(added["ok"], true);
    let id = &added["result"]["account"]["id"];
    let replace = Uuid::now_v7();
    for (op, operation, saved_args, other_args) in [
        (
            "account.key_add",
            add,
            json!({"client": "codex", "key": first}),
            json!({"client": "codex", "key": second}),
        ),
        (
            "account.key_replace",
            replace,
            json!({"account_id": id, "key": second}),
            json!({"account_id": id, "key": first}),
        ),
    ] {
        let saved = write(&core, &mut *stream, op, operation, saved_args.clone());
        assert_eq!(saved["result"]["account"]["id"], *id);
        let refused = write(&core, &mut *stream, op, operation, other_args);
        assert_eq!(refused["error"]["code"], "op_id_conflict");
        assert_eq!(refused["error"]["details"]["reason"], "key_replay_changed");
        let reply = refused.to_string();
        assert!(!reply.contains(&first) && !reply.contains(&second));
        let same = write(&core, &mut *stream, op, operation, saved_args);
        assert_eq!(same["result"], saved["result"]);
    }
    let listed = core.request(&mut *stream, 3, "account.list", json!({"client": "codex"}));
    assert_eq!(listed["result"]["accounts"].as_array().unwrap().len(), 1);
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn adding_the_first_key_account_does_not_make_it_the_default() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::openai(vec![(&key, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let added = write(
        &core,
        &mut *stream,
        "account.key_add",
        Uuid::now_v7(),
        json!({"client": "codex", "key": key}),
    );
    assert_eq!(added["result"]["account"]["is_default"], false);
    let listed = core.request(&mut *stream, 3, "account.list", json!({"client": "codex"}));
    let accounts = listed["result"]["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0]["id"], added["result"]["account"]["id"]);
    assert_eq!(accounts[0]["is_default"], false);
    core.stop(&mut *stream);
    vendor.finish();
}

struct CodexOnPath {
    delegate: Arc<dyn Shells>,
    codex: PathBuf,
}

impl Shells for CodexOnPath {
    fn default_shell(&self) -> Result<ShellInfo, PlatformError> {
        self.delegate.default_shell()
    }

    fn available(&self) -> Result<Vec<ShellInfo>, PlatformError> {
        self.delegate.available()
    }

    fn base_environment(&self, refresh: bool) -> Result<BaseEnvironment, PlatformError> {
        self.delegate.base_environment(refresh)
    }

    fn resolve_program(&self, name: &OsStr, env: &Environment) -> Result<PathBuf, PlatformError> {
        if name == "codex" {
            return Ok(self.codex.clone());
        }
        self.delegate.resolve_program(name, env)
    }
}

#[test]
fn codex_key_models_are_in_both_the_vendor_and_installed_catalogues() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = synthetic_key();
    let vendor = Vendor::openai(vec![(&stand_in, 200)]);
    let (mut platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    fs::create_dir_all(platform.paths.home()).unwrap();
    let filename = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        "codex.exe"
    } else {
        "codex"
    };
    let program = root.path().join(filename);
    fs::write(&program, "fixture executable").unwrap();
    platform.shells = Arc::new(CodexOnPath {
        delegate: platform.shells.clone(),
        codex: program.clone(),
    });
    machine.register_program(
        &program,
        Arc::new(|ctx, args| {
            if args == ["debug", "models", "--bundled"] {
                ctx.write_out(
                    br#"{"models":[
                        {"slug":"test-model","visibility":"list","supported_in_api":true,"display_name":"Codex model"},
                        {"slug":"client-only","visibility":"list","supported_in_api":true}
                    ]}"#,
                )
                .unwrap();
                ctx.exit(0);
            } else {
                ctx.exit(1);
            }
        }),
    );
    let (mut core, _, mut stream) = serve(platform, machine, &vendor);
    let added = write(
        &core,
        &mut *stream,
        "account.key_add",
        Uuid::now_v7(),
        json!({"client": "codex", "key": stand_in}),
    );
    assert_eq!(added["ok"], true);
    let models = added["result"]["models"].as_array().unwrap();
    assert_eq!(
        models.len(),
        1,
        "only the intersection belongs in the picker"
    );
    assert_eq!(models[0]["id"], "test-model");
    assert_eq!(models[0]["display_name"], "Codex model");
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_person_cannot_open_a_terminal_bound_to_a_key_without_a_limit() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::start(vec![(&key, 200)]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let (_, id) = add(&core, &mut *stream, &key);
    let refused = write(
        &core,
        &mut *stream,
        "terminal.create",
        Uuid::now_v7(),
        json!({
            "cwd": {"kind": "path", "path": root.path()},
            "accounts": [{"client": "claude_code", "account_id": id, "resolved_by": "explicit"}]
        }),
    );
    assert!(
        refused["error"]["code"] == "account_unusable"
            && refused["error"]["details"]["reason"] == "key_spending_off"
            && refused["error"]["admitted"] == false,
        "a manual terminal must refuse an owned key without a limit"
    );
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn rejected_replacement_preserves_the_key_and_deletion_keeps_the_marker() {
    let root = tempfile::tempdir().unwrap();
    let old = synthetic_key();
    let rejected = synthetic_key();
    let replacement = synthetic_key();
    let vendor = Vendor::start(vec![
        (&old, 200),
        (&rejected, 401),
        (&old, 200),
        (&replacement, 200),
    ]);
    let (mut core, _, mut stream) = start(root.path(), &vendor);
    let (_, id) = add(&core, &mut *stream, &old);
    let refused = write(
        &core,
        &mut *stream,
        "account.key_replace",
        Uuid::now_v7(),
        json!({"account_id": id, "key": rejected}),
    );
    assert_eq!(refused["error"]["code"], "key_unusable");
    assert_eq!(refused["error"]["details"]["reason"], "rejected");
    let checked = core.request(
        &mut *stream,
        3,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(checked["result"]["payer"], "key");
    let changed = write(
        &core,
        &mut *stream,
        "account.key_replace",
        Uuid::now_v7(),
        json!({"account_id": id, "key": replacement}),
    );
    assert_eq!(changed["result"]["account"]["id"], id);
    let op = Uuid::now_v7();
    for _ in 0..2 {
        let removed = write(
            &core,
            &mut *stream,
            "account.key_remove",
            op,
            json!({"account_id": id}),
        );
        assert_eq!(removed["result"]["account"]["key"]["state"], "missing");
        assert!(removed["result"]["account"].get("payer_ref").is_none());
    }
    let checked = core.request(
        &mut *stream,
        3,
        "account.key_check",
        json!({"account_id": id}),
    );
    assert_eq!(checked["error"]["details"]["reason"], "key_missing");
    core.stop(&mut *stream);
    vendor.finish();
}

#[test]
fn a_restored_account_without_its_key_reports_missing_and_cannot_start() {
    let root = tempfile::tempdir().unwrap();
    let key = synthetic_key();
    let vendor = Vendor::start(vec![(&key, 200)]);
    let (mut original, _, mut stream) = start(root.path(), &vendor);
    let (op, id) = add(&original, &mut *stream, &key);
    original.stop(&mut *stream);
    // Restore without the selected entry, but with a newer entry this backup never saw.
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let slot = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    let newer = SecretKey {
        account: format!("account-key:{}:{}", id.as_str().unwrap(), Uuid::now_v7()),
    };
    let newer_key = SecretValue::new(synthetic_key().into_bytes()).unwrap();
    platform
        .secrets
        .set(&newer, "Stand-in", &newer_key, Interaction::NotAllowed)
        .unwrap();
    let (mut restored, machine, mut stream) = serve(platform, machine, &vendor);
    let secrets = machine.another_instance().secrets;
    assert!(
        secrets
            .get(&slot, Interaction::NotAllowed)
            .unwrap()
            .is_none()
    );
    assert!(
        secrets
            .get(&newer, Interaction::NotAllowed)
            .unwrap()
            .is_some(),
        "restoring the database must preserve a newer entry it cannot identify"
    );
    let list = restored.request(
        &mut *stream,
        3,
        "account.list",
        json!({"client": "claude_code"}),
    );
    let account = &list["result"]["accounts"][0];
    assert_eq!(account["id"], id);
    assert_eq!(account["key"]["state"], "missing");
    assert!(account.get("payer_ref").is_none());
    let refused = restored.request(
        &mut *stream,
        4,
        "account.resolve",
        json!({"client": "claude_code", "account_id": id}),
    );
    assert_eq!(refused["error"]["details"]["reason"], "key_missing");
    restored.stop(&mut *stream);
    vendor.finish();
}
