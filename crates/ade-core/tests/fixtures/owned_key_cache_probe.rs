//! Synthetic key rotation and typed 401 evidence, through the real core on the hosted carrier.
use super::Core;
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const SHORT: Duration = Duration::from_secs(35);

fn wait<T>(label: &str, bound: Duration, mut sample: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(value) = sample() {
            return value;
        }
        assert!(started.elapsed() < bound, "fixture timed out: {label}");
        thread::sleep(Duration::from_millis(150));
    }
}

fn counts(dir: &Path) -> Value {
    fs::read(dir.join("counts.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn count(dir: &Path, name: &str) -> u64 {
    counts(dir)[name].as_u64().unwrap_or_default()
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

fn original_process(client: &str, home: &Path, mode: &str) -> u32 {
    let name = if client == "claude" {
        "CLAUDE_CONFIG_DIR"
    } else {
        "CODEX_HOME"
    };
    let home = format!("{name}={}", home.display());
    let mut clients = fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let exe = fs::read_link(entry.path().join("exe")).ok()?;
            if exe.file_name() != Some(OsStr::new(client)) {
                return None;
            }
            let env = fs::read(entry.path().join("environ")).ok()?;
            let mut values = env.split(|byte| *byte == 0);
            if !values.any(|value| value == home.as_bytes()) {
                return None;
            }
            if client == "claude" {
                let ttl = env
                    .split(|byte| *byte == 0)
                    .find_map(|value| value.strip_prefix(b"CLAUDE_CODE_API_KEY_HELPER_TTL_MS="));
                assert_eq!(
                    ttl == Some(b"60000"),
                    mode == "60s",
                    "synthetic Claude TTL mode"
                );
                assert!(
                    mode == "60s" || ttl.is_none(),
                    "default Claude TTL was overridden"
                );
            }
            Some(pid)
        });
    let pid = clients
        .next()
        .expect("the native client for the synthetic account");
    assert!(
        clients.next().is_none(),
        "several native clients own the synthetic account"
    );
    pid
}

fn codex_trust(core: &mut Core, terminal: &Value) {
    const TRUST: &str = "Trust all and continue";
    let mut requested = false;
    core.until("the warm Codex turn", |core| {
        let screen = core.screen(terminal);
        if screen.contains(TRUST) && !requested {
            core.types(terminal, "2");
            thread::sleep(Duration::from_secs(1));
            if core.screen(terminal).lines().any(|line| {
                line.trim_start()
                    .strip_prefix('›')
                    .is_some_and(|selected| selected.contains(TRUST))
            }) {
                core.types(terminal, "\r");
                requested = true;
            }
        }
        screen.contains("stand-in-ok").then_some(())
    });
}

fn rollout(sessions: &Path, id: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(sessions).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = rollout(&path, id) {
                return Some(found);
            }
        } else if path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| {
                name.starts_with("rollout-") && name.ends_with(&format!("-{id}.jsonl"))
            })
        {
            return Some(path);
        }
    }
    None
}

fn bound_rollout(core: &mut Core, terminal: &Value, home: &Path) -> PathBuf {
    core.until("the verified Codex session and rollout", |core| {
        let tab = core.tab(terminal);
        let session = &tab["agent"]["session"];
        if session["verification"] != "verified" {
            return None;
        }
        rollout(&home.join("sessions"), session["id"].as_str()?)
    })
}

fn submit(core: &mut Core, terminal: &Value, generation: &Value, client: &str, text: &str) {
    if client == "claude" {
        // Use the same UUIDv4 namespace as the browser's managed composer.
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).expect("managed fixture turn id");
        let id = uuid::Builder::from_random_bytes(bytes).into_uuid();
        let reply = core.fixture_reply(
            "dialogue.turn",
            json!({
                "terminal_id": terminal, "expect_generation": generation,
                "action": {"kind":"submit", "id":id, "text":text}
            }),
            None,
        );
        if reply["ok"] != true {
            println!("cache-dialogue-reply {reply}");
        }
        assert!(reply["ok"] == true, "managed fixture turn refused");
    } else {
        core.types(terminal, text);
        // Give the TUI time to commit the typed burst before sending Enter.
        thread::sleep(Duration::from_secs(1));
        core.types(terminal, "\r");
    }
}

fn typed_unauthorized(info: &Value) -> bool {
    info == "unauthorized"
        || info
            .as_object()
            .is_some_and(|value| value.contains_key("unauthorized"))
}

fn codex_refusal(
    core: &mut Core,
    terminal: &Value,
    generation: &Value,
    home: &Path,
    dir: &Path,
    pid: u32,
) {
    let path = bound_rollout(core, terminal, home);
    let before = fs::read_to_string(&path).unwrap().lines().count();
    fs::write(dir.join("reject"), "").unwrap();
    submit(
        core,
        terminal,
        generation,
        "codex",
        "Reply to the refusal fixture",
    );
    let started = Instant::now();
    let (ended, completion, other) = loop {
        let contents = fs::read_to_string(&path).unwrap();
        let mut ended = false;
        let mut completion = false;
        let mut other = false;
        for line in contents.lines().skip(before) {
            let Ok(row) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if row["type"] != "event_msg" {
                continue;
            }
            let entry = &row["payload"];
            let closing = matches!(
                entry["type"].as_str(),
                Some("task_complete" | "turn_complete")
            );
            let code = typed_unauthorized(&entry["error"]["codex_error_info"]);
            ended |= closing || entry["type"] == "turn_aborted";
            completion |= closing && code;
            other |= !closing && (code || typed_unauthorized(&entry["codex_error_info"]));
        }
        if completion
            || (ended && count(dir, "rejected") > 0)
            || started.elapsed() >= Duration::from_secs(120)
        {
            break (ended, completion, other);
        }
        thread::sleep(Duration::from_millis(250));
    };
    let rejected = count(dir, "rejected");
    println!(
        "cache-401 bound=true ended={ended} signed={rejected} typed-completion={completion} typed-other={other}"
    );
    assert_eq!(
        core.tab(terminal)["generation"],
        *generation,
        "fixture generation changed"
    );
    if core.tab(terminal)["state"] == "running" {
        assert_eq!(original_process("codex", home, "401"), pid);
    }
    assert!(
        rejected > 0,
        "the official client made no signed request that received 401"
    );
    assert_eq!(count(dir, "foreign"), 0);
    assert_eq!(count(dir, "b"), 0);
    assert!(
        completion,
        "the bound rollout did not show a typed unauthorized completion"
    );
}

pub(super) fn run(client: &str, configure: impl FnOnce(&Core)) {
    let binary = PathBuf::from(std::env::var_os("ADE_924_PROBE_BINARY").unwrap());
    let dir = PathBuf::from(std::env::var_os("ADE_924_PROBE_DIRECTORY").unwrap());
    let mode = std::env::var("ADE_924_PROBE_MODE").unwrap();
    let seed = std::env::var("ADE_924_PROBE_SEED").unwrap();
    let admission = dir.join("admission");
    assert!(!admission.exists());
    let (client_id, prefix) = if client == "claude" {
        ("claude_code", "sk-ant-api03-probe")
    } else {
        ("codex", "sk-probe")
    };
    println!("cache-stage enrollment");
    let mut core = Core::start(client, &binary);
    configure(&core);
    let added = core.fixture_reply(
        "account.key_add",
        json!({
            "client":client_id, "label":"ADE fixture launch", "key":format!("{prefix}-{seed}"),
        }),
        Some(Uuid::now_v7()),
    );
    assert!(added["ok"] == true, "synthetic enrollment refused");
    let account = &added["result"]["account"];
    let id = account["id"].as_str().unwrap();
    let home = PathBuf::from(account["home"]["path"].as_str().unwrap());
    if client == "claude" {
        fs::write(
            home.join(".claude.json"),
            r#"{"hasCompletedOnboarding":true,"theme":"dark"}"#,
        )
        .unwrap();
    }
    let project = core.project("stand-in");
    core.read(
        "project.set_agent_mode",
        json!({"project_id":project, "mode":"team"}),
    );
    core.read(
        "account.project.set",
        json!({
            "project_id":project, "allowed":[{"account_id":id,"spend_cap":null}], "auto_move":true
        }),
    );
    let args = json!({
        "project_id":project, "role":{"key":"probe","title":"Probe"},
        "client":client_id, "account_id":id, "cwd":{"kind":"project"},
        "control":{"set":"worker"}, "prompt":"Reply to the warm fixture.",
    });
    println!("cache-stage unadmitted");
    let refused = core.fixture_reply("agent.start", args.clone(), Some(Uuid::now_v7()));
    assert!(refused["error"]["details"]["reason"] == "key_spending_off");
    assert_eq!(count(&dir, "old"), 0);
    assert_eq!(count(&dir, "b"), 0);
    let mut args = args;
    if client == "claude" {
        args["managed"] = json!(true);
    }
    fs::write(&admission, id).unwrap();
    println!("cache-stage warm");
    let started = core.fixture_reply("agent.start", args, Some(Uuid::now_v7()));
    assert!(
        started["ok"] == true,
        "synthetic linked client failed to start"
    );
    let terminal = &started["result"]["terminal"]["id"];
    let generation = &started["result"]["terminal"]["generation"];
    if client == "codex" {
        codex_trust(&mut core, terminal);
    }
    wait("warm signed answer", SHORT, || {
        (count(&dir, "old") > 0 && core.tab(terminal)["agent"]["state"] == "waiting_input")
            .then_some(())
    });
    let pid = original_process(client, &home, &mode);
    if mode == "401" {
        println!("cache-stage rejected-turn");
        codex_refusal(&mut core, terminal, generation, &home, &dir, pid);
        return;
    }

    println!("cache-stage replaced");
    let replaced = core.fixture_reply(
        "account.key_replace",
        json!({
            "account_id":id, "key":format!("{prefix}-{seed}-next"),
        }),
        Some(Uuid::now_v7()),
    );
    assert!(replaced["ok"] == true, "synthetic replacement refused");
    fs::write(dir.join("replaced-at"), now_ms().to_string()).unwrap();
    let started = Instant::now();
    let duration = Duration::from_secs(if mode == "default" { 330 } else { 90 });
    let mut next = Duration::from_secs(5);
    let mut turn = 0;
    while next <= duration || count(&dir, "new") > 0 {
        thread::sleep(next.saturating_sub(started.elapsed()));
        turn += 1;
        assert_eq!(
            core.tab(terminal)["generation"],
            *generation,
            "fixture generation changed"
        );
        assert_eq!(original_process(client, &home, &mode), pid);
        let before = counts(&dir);
        let old = before["old"].as_u64().unwrap_or_default();
        let new = before["new"].as_u64().unwrap_or_default();
        println!(
            "cache sample turn={turn} at-ms={}",
            started.elapsed().as_millis()
        );
        submit(
            &mut core,
            terminal,
            generation,
            client,
            &format!("Reply to fixture turn {turn}"),
        );
        wait("signed cache sampling turn", SHORT, || {
            (count(&dir, "old") + count(&dir, "new") > old + new
                && core.tab(terminal)["agent"]["state"] == "waiting_input")
                .then_some(())
        });
        if new > 0 {
            assert!(count(&dir, "new") > new, "confirmation used no new key");
            assert_eq!(count(&dir, "old"), old, "confirmation reused the old key");
            break;
        }
        next += Duration::from_secs(5);
        while next < started.elapsed() {
            next += Duration::from_secs(5);
        }
    }
    assert!(turn > 0);
    assert_eq!(
        core.tab(terminal)["generation"],
        *generation,
        "fixture generation changed"
    );
    assert_eq!(original_process(client, &home, &mode), pid);
    assert_eq!(count(&dir, "foreign"), 0);
    assert_eq!(count(&dir, "b"), 0);
    println!(
        "cache-rotation same-process=true turns={turn} old={} new={} B=0",
        count(&dir, "old"),
        count(&dir, "new")
    );
}
