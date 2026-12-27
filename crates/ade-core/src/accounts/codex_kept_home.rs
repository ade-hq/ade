//! homes.md 3.2 and S11-b: in a kept Codex home with an approved, enabled plugin hook, the
//! account probe of accounts.md 1.5 sends only `initialize`, `initialized` and its one read, never
//! `hooks/list`, so the `.hook-trust` baseline that listing can write never appears. The fake
//! app-server writes that baseline exactly when it is asked for `hooks/list`, as Codex does for
//! such a plugin hook.

use std::{
    io::{BufRead, BufReader, PipeReader, PipeWriter, Write},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{ACCOUNT_READ, LIMITS_READ, exchange};

fn fake_app_server(
    requests: PipeReader,
    mut writer: PipeWriter,
    home: &Path,
    seen: Arc<Mutex<Vec<String>>>,
) {
    let mut reader = BufReader::new(requests);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        seen.lock().unwrap().push(method.clone());
        if method == "hooks/list" {
            let baseline = home.join(".hook-trust");
            std::fs::create_dir_all(&baseline).unwrap();
            std::fs::write(baseline.join("plugin-baseline"), "{}").unwrap();
        }
        let Some(id) = message.get("id") else {
            continue;
        };
        let result = match method.as_str() {
            "account/read" => json!({"requiresOpenaiAuth": true, "account": null}),
            "account/rateLimits/read" => {
                json!({"rateLimits": {"limitId": "codex", "primary": null, "secondary": null}})
            }
            _ => json!({}),
        };
        if writeln!(writer, "{}", json!({"id": id, "result": result})).is_err() {
            return;
        }
    }
}

#[test]
fn the_probe_of_a_kept_home_sends_no_hooks_list_and_leaves_no_hook_trust() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    std::fs::write(
        home.join("config.toml"),
        "[plugins.\"demo@market\"]\nenabled = true\n\n[hooks.state.\"demo@market:hooks/hooks.json:session_start:0:0\"]\ntrusted_hash = \"sha256:a\"\n",
    )
    .unwrap();
    for request in [ACCOUNT_READ, LIMITS_READ] {
        let (server_reads, client_writes) = std::io::pipe().unwrap();
        let (client_reads, server_writes) = std::io::pipe().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let served = home.clone();
        let fake =
            thread::spawn(move || fake_app_server(server_reads, server_writes, &served, log));
        // The probe's input closes when it returns, which ends the fake server.
        let result = exchange(
            Box::new(client_writes),
            Box::new(client_reads),
            request,
            Instant::now() + Duration::from_secs(10),
            &|| false,
        );
        assert!(result.is_some(), "the probe got its answer");
        fake.join().unwrap();
        let seen = seen.lock().unwrap().clone();
        assert!(
            !seen.iter().any(|method| method == "hooks/list"),
            "{seen:?}"
        );
        assert_eq!(seen[..2], ["initialize", "initialized"]);
        assert_eq!(seen.len(), 3);
        assert!(!home.join(".hook-trust").exists());
    }
}
