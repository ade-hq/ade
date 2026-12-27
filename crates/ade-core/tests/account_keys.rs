//! Account key operations through the real core with a local stand-in for the vendor and key store.
#![cfg(feature = "test-loopback")]

#[allow(dead_code)]
mod service_helpers;

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_core::supervisor::run_with_account_key_vendor;
use ade_platform::{
    Interaction, IpcStream, SecretKey,
    fake::{FakeConfig, FakeHandle, platform},
};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use url::Url;
use uuid::Uuid;

struct Vendor {
    origin: Url,
    task: JoinHandle<()>,
}

impl Vendor {
    fn start(replies: Vec<(&str, u16)>) -> Self {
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
                        && name.eq_ignore_ascii_case("x-api-key")
                    {
                        found = value.trim() == expected;
                    }
                }
                assert!(found, "stand-in did not receive the expected key");
                let (result, body) = if status == 200 {
                    (
                        "200 OK",
                        r#"{"data":[{"type":"model","id":"test-model","display_name":"Test model","lifecycle":"active"}],"has_more":false}"#,
                    )
                } else {
                    (
                        "401 Unauthorized",
                        r#"{"error":{"type":"authentication_error"}}"#,
                    )
                };
                write!(
                    stream,
                    "HTTP/1.1 {result}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAnthropic-Organization-Id: stand-in-org-b1c9\r\nConnection: close\r\n\r\n{body}",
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
    let address = vendor.origin.clone();
    let core = Core::start_with(platform, machine.another_instance(), |platform| {
        run_with_account_key_vendor(platform, address)
    });
    let mut stream = core.connect();
    let mut hello = hello();
    hello["features"] = json!(["accounts"]);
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

#[test]
fn migration_43_allows_key_add_after_a_version_42_store() {
    let root = tempfile::tempdir().unwrap();
    let empty_vendor = Vendor::start(Vec::new());
    let (mut original, _, mut stream) = start(root.path(), &empty_vendor);
    let database = original.client.paths.dirs().state.join("ade.sqlite3");
    original.stop(&mut *stream);
    drop(original);
    empty_vendor.finish();

    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "ALTER TABLE accounts DROP COLUMN key_binding; PRAGMA user_version = 42;",
            )
            .unwrap();
    }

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
    assert!(version >= 43);
    let bindings: i64 = connection
        .query_row(
            "SELECT count(*) FROM accounts WHERE key_binding IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bindings, 1);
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
    let refused = core.request(
        &mut *stream,
        4,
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
    // Model restoring the same store onto a computer whose password store has no entry.
    let (mut restored, machine, mut stream) = start(root.path(), &vendor);
    let slot = SecretKey {
        account: format!("account-key:{}:{op}", id.as_str().unwrap()),
    };
    assert!(
        machine
            .another_instance()
            .secrets
            .get(&slot, Interaction::NotAllowed)
            .unwrap()
            .is_none()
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
