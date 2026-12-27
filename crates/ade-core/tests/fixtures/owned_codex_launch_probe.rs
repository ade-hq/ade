//! Carrier-only test of a linked key and user endpoint through the real Codex launch.

use std::{fs, io::ErrorKind, path::PathBuf, thread, time::Duration};

use serde_json::{Value, json};

use super::{Core, TRUST};

fn start_result(stage: &str, reply: &Value) {
    fn field(value: &Value) -> &str {
        value
            .as_str()
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 64
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            })
            .unwrap_or("none")
    }
    let error = &reply["error"];
    println!(
        "ADE924 codex-start={stage} ok={} code={} reason={}",
        reply["ok"] == true,
        field(&error["code"]),
        field(&error["details"]["reason"]),
    );
}

#[test]
#[ignore = "real Codex and isolated carrier admission fixture"]
fn linked_codex_key_refuses_a_foreign_user_address() {
    let binary = PathBuf::from(std::env::var_os("ADE_CODEX").unwrap());
    let admission = PathBuf::from(std::env::var_os("ADE_924_PROBE_ADMISSION").unwrap());
    let observed = PathBuf::from(std::env::var_os("ADE_924_PROBE_OBSERVATIONS").unwrap());
    let seed = std::env::var("ADE_924_PROBE_SEED").unwrap();
    let counts = || {
        fs::read(&observed)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default()
    };
    assert!(!admission.exists());

    println!("ADE924 stage=core-start");
    let mut core = Core::start("codex", &binary);
    println!("ADE924 stage=enrollment");
    let added = core.fixture_reply(
        "account.key_add",
        json!({"client":"codex", "label":"ADE fixture launch", "key":format!("sk-probe-{seed}")}),
    );
    assert!(added["ok"] == true, "synthetic enrollment refused");
    let account = &added["result"]["account"];
    assert!(account["key"]["state"] == "stored");
    let id = account["id"].as_str().unwrap();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    let project = core.project("stand-in");
    core.read(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    );
    core.read(
        "account.project.set",
        json!({"project_id":project,"allowed":[{"account_id":id,"spend_cap":null}],"auto_move":true}),
    );
    let args = json!({
        "project_id":project,"role":{"key":"probe","title":"Probe"},
        "client":"codex","account_id":id,"cwd":{"kind":"project"},
        "control":{"set":"worker"},"prompt":"Reply to this fixture.",
    });
    let config = home.join("config.toml");
    let original = match fs::read(&config) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => panic!("reading fixture config failed: {:?}", error.kind()),
    };
    let alternate: &[u8] = b"openai_base_url = 'http://127.0.0.1:47125/v1'\n";
    fs::write(&config, alternate).unwrap();

    println!("ADE924 stage=unadmitted");
    let refused = core.fixture_reply("agent.start", args.clone());
    start_result("unadmitted", &refused);
    assert!(refused["error"]["details"]["reason"] == "key_spending_off");
    fs::write(&admission, id.as_bytes()).unwrap();

    println!("ADE924 stage=foreign-user-address");
    let refused = core.fixture_reply("agent.start", args.clone());
    start_result("foreign-user-address", &refused);
    let details = &refused["error"]["details"];
    assert!(refused["ok"] == false);
    assert!(refused["error"]["code"] == "account_unusable");
    assert!(details["reason"] == "key_route");
    assert!(details["account_id"] == id);
    assert!(details["vendor"] == "OpenAI");
    assert!(details["path"].as_str() == config.to_str());
    assert!(details["host"] == "127.0.0.1");
    assert!(fs::read(&config).unwrap().as_slice() == alternate);
    let before = counts();
    assert_eq!(before["A"]["messages"].as_u64().unwrap_or_default(), 0);
    assert_eq!(before["B"]["requests"].as_u64().unwrap_or_default(), 0);
    println!(
        "codex-user refusal=key_route file=config.toml host=127.0.0.1 unchanged=true A-messages=0 B-requests=0"
    );

    if let Some(bytes) = original {
        fs::write(&config, bytes).unwrap();
    } else {
        fs::remove_file(&config).unwrap();
    }
    println!("ADE924 stage=clean-start");
    let started = core.fixture_reply("agent.start", args);
    start_result("clean-start", &started);
    assert!(started["ok"] == true, "clean linked-key start was refused");
    let terminal = &started["result"]["terminal"]["id"];
    assert!(terminal.is_string());
    println!("ADE924 stage=clean-turn");
    core.until("helper-authenticated Codex answer", |core| {
        let screen = core.screen(terminal);
        if screen.contains(TRUST) {
            core.types(terminal, "2");
            thread::sleep(Duration::from_secs(1));
            if core.screen(terminal).lines().any(|line| {
                line.trim_start()
                    .strip_prefix('›')
                    .is_some_and(|selected| selected.contains(TRUST))
            }) {
                core.types(terminal, "\r");
            }
        }
        screen.contains("stand-in-ok").then_some(())
    });
    let finished = counts();
    let messages = finished["A"]["messages"].as_u64().unwrap();
    let owned = finished["A"]["owned"].as_u64().unwrap();
    let refused = finished["B"]["requests"].as_u64().unwrap();
    assert!(owned >= 1);
    assert_eq!(messages, owned);
    assert_eq!(refused, 0);
    println!("codex-user fixed=true refusal=key_route A={messages}/{owned} B={refused}/0");
    fs::remove_file(admission).unwrap();
}
