#[allow(dead_code)]
mod service_helpers;

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use ade_core::wire::{DecodeError, RequestDecoder};
use ade_platform::fake::{FakeConfig, platform};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use tracing::level_filters::LevelFilter;
use uuid::Uuid;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn malformed_key_request(stand_in: &str, op: &str) -> Value {
    // A nested value cannot be a key. This reaches schema diagnostics without a vendor call.
    let mut args = json!({"key": {"input": stand_in}});
    match op {
        "account.key_add" => args["client"] = json!("claude_code"),
        "account.key_replace" => args["account_id"] = json!(Uuid::now_v7()),
        _ => unreachable!("unexpected key operation"),
    }
    json!({"t": "req", "id": 2, "op": op, "op_id": Uuid::now_v7(), "args": args})
}

#[test]
fn account_key_schema_failures_keep_the_submitted_key_out_of_the_wire_log() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = ade_core::log::subscriber(LevelFilter::TRACE, move || writer.clone());
    tracing::subscriber::set_global_default(subscriber).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(dir.path())).unwrap();
    let mut core = Core::start(platform, machine.another_instance());
    let mut peer = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts"]);
    core.write(&mut *peer, &greeting);
    assert_eq!(core.read(&mut *peer)["t"], "welcome");
    core.wait_initialized(&mut *peer);

    let mut checked = Vec::new();
    for op in ["account.key_add", "account.key_replace"] {
        let stand_in = format!("stand-in-{}", Uuid::now_v7().simple());
        core.write(&mut *peer, &malformed_key_request(&stand_in, op));
        checked.push((op, stand_in, core.read(&mut *peer)));
    }
    core.stop(&mut *peer);

    let captured = log.0.lock().unwrap();
    let text = String::from_utf8_lossy(&captured);
    for (op, stand_in, reply) in checked {
        assert_eq!(reply["error"]["code"], "invalid_argument");
        assert!(
            !reply.to_string().contains(&stand_in),
            "the response echoed the key"
        );
        assert!(
            text.contains(&format!("op={op}")),
            "the request was not logged"
        );
        assert!(!text.contains(&stand_in), "the wire log echoed the key");
    }
}

#[test]
fn account_key_decoder_error_debug_is_safe_to_put_in_a_panic_message() {
    let decoder = RequestDecoder::new().unwrap();
    for op in ["account.key_add", "account.key_replace"] {
        let stand_in = format!("stand-in-{}", Uuid::now_v7().simple());
        let error = decoder
            .decode_with_features(malformed_key_request(&stand_in, op), false, true)
            .err()
            .expect("a malformed key request must fail decoding");
        assert!(
            matches!(error, DecodeError::InvalidArgument { .. }),
            "the decoder must reject the key argument of a known operation"
        );

        // This is the spelling used by Result::unwrap when it prints the error in a panic.
        let diagnostic = format!("{error:?}");
        assert!(
            !diagnostic.contains(&stand_in),
            "the panic text echoed the key"
        );
    }
}
