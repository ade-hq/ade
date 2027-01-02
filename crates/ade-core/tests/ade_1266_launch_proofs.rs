//! Linux terminal only. The real core owns the PTY, accounts, generations and hook admission.
//! The fixture launcher adds the candidate option immediately before the pinned client starts.
#![cfg(all(feature = "test-loopback", target_os = "linux"))]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "fixtures/ade_1266_loopback.rs"]
mod loopback;
#[allow(dead_code)]
#[path = "fixtures/real_client.rs"]
mod real_client;
use loopback::{
    Client,
    Client::{Claude, Codex},
    service,
};
use real_client::Core;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    New,
    Resume,
    Move,
    Cap,
    Environment,
}

struct Account {
    id: Value,
    home: PathBuf,
    label: &'static str,
}

fn account(core: &mut Core, client: Client, label: &'static str, cap: bool) -> Account {
    let row = core.write(
        "account.create",
        json!({"client":client.account(), "label":label,
        "kind":"subscription", "overage":"none"}),
    )["account"]
        .clone();
    let home = PathBuf::from(row["home"]["path"].as_str().unwrap());
    loopback::sign_in(client, &home, label, cap);
    let id = row["id"].clone();
    let checked = core.read("account.check_sign_in", json!({"account_id":id}));
    assert_eq!(
        checked["account"]["sign_in"]["state"], "signed_in",
        "{label} sign-in"
    );
    Account { id, home, label }
}

fn launch_core(client: Client, scratch: &Path, environment: bool) -> Core {
    let vendor = PathBuf::from(std::env::var("ADE_VENDOR").unwrap())
        .canonicalize()
        .unwrap();
    let launcher = scratch.join("launcher");
    let script = format!(
        r#"#!/bin/bash
set -eu
vendor='{}'
scratch='{}'
mode=
home=
case "${{1-}}" in
  --session-id) mode=new; home=$CLAUDE_CONFIG_DIR ;;
  --resume) mode=resume; home=$CLAUDE_CONFIG_DIR ;;
  --no-daemon)
    mode=new
    home=$CODEX_HOME
    for arg in "$@"; do
      if [[ $arg == resume ]]; then mode=resume; fi
    done ;;
  *) exec "$vendor" "$@" ;;
esac
for arg in "$@"; do
  case "$arg" in
    --autocompact*|model_auto_compact_token_limit=*) exit 41 ;;
  esac
done
value=$(<"$scratch/value")
case "$value" in
  none) ;;
  160000|300000|500000)
    if [[ $1 == --no-daemon ]]; then
      set -- -c "model_auto_compact_token_limit=$value" "$@"
    else
      set -- --autocompact "$value" "$@"
    fi ;;
  *) exit 42 ;;
esac
unset CLAUDE_CODE_AUTO_COMPACT_WINDOW
if [[ {} == yes ]]; then export CLAUDE_CODE_AUTO_COMPACT_WINDOW=300000; fi
if [[ $1 == -c || $1 == --no-daemon ]]; then export RUST_LOG=codex_core::session::turn=trace; fi
printf '%s %s %s\n' "$mode" "$value" "$home" >> "$scratch/launches"
exec "$vendor" "$@"
"#,
        vendor.display(),
        scratch.display(),
        if environment { "yes" } else { "no" }
    );
    fs::write(&launcher, script).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    let core = Core::start(client.command(), &launcher);
    if client == Codex {
        // Use the recognised npm layout so ADE can bind the real executable after exec.
        // A plain wrapper leaves the native process unverified.
        let bin = core.root.join("bin");
        let package = bin.join("node_modules/@openai/codex");
        let native = package.join("vendor/x86_64-unknown-linux-musl/bin/codex");
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        symlink(&vendor, native).unwrap();
        fs::create_dir_all(package.join("bin")).unwrap();
        fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let script = package.join("bin/codex.js");
        fs::rename(bin.join("codex"), &script).unwrap();
        symlink(script, bin.join("codex")).unwrap();
    }
    core
}

fn select(scratch: &Path, value: Option<u64>) {
    fs::write(
        scratch.join("value"),
        value.map_or_else(|| "none".to_owned(), |n| n.to_string()),
    )
    .unwrap();
}

fn check_launch(scratch: &Path, account: &Account, generation: usize, value: Option<u64>) {
    let launches = fs::read_to_string(scratch.join("launches")).unwrap();
    let mode = if generation == 1 { "new" } else { "resume" };
    let requested = value.map_or_else(|| "none".to_owned(), |n| n.to_string());
    let expected = format!("{mode} {requested} {}", account.home.display());
    assert_eq!(launches.lines().count(), generation);
    assert!(
        launches.lines().last() == Some(expected.as_str()),
        "wrong launch, generation or home"
    );
    println!(
        "generation={generation} account={} mode={mode} requested={requested}",
        account.label
    );
}

fn trust(core: &mut Core, id: &Value) {
    const TRUST: &str = "Trust all and continue";
    if core.screen(id).contains(TRUST) {
        core.types(id, "2");
        thread::sleep(Duration::from_secs(1));
        if core.screen(id).lines().any(|line| {
            line.trim_start()
                .strip_prefix('›')
                .is_some_and(|selected| selected.contains(TRUST))
        }) {
            core.types(id, "\r");
        }
    }
}

fn send(core: &mut Core, id: &Value, prompt: &str) {
    core.types(id, prompt);
    core.types(id, "\r");
}

fn finished(
    core: &mut Core,
    client: Client,
    id: &Value,
    account: &Account,
    prompt: &str,
    history: bool,
) -> Value {
    let tab = core.until("a completed reply in the verified terminal", |core| {
        if client == Codex {
            trust(core, id);
        }
        let tab = core.tab(id);
        let agent = &tab["agent"];
        (agent["session"]["verification"] == "verified"
            && agent["session"]["resumable"] == true
            && service().answered(account.label, history)
            && core.screen(id).contains(&format!("Reply{prompt}"))
            && agent["state"] == "waiting_input")
            .then_some(tab)
    });
    assert_eq!(tab["accounts"][0]["account_id"], account.id);
    tab["agent"]["session"]["id"].clone()
}

fn move_account(core: &mut Core, terminal: &Value, target: &Account, session: &Value) {
    send(core, terminal, "ProbeLimit");
    core.until("the source at its synthetic limit", |core| {
        (service().full() && core.tab(terminal)["agent"]["state"] == "at_limit").then_some(())
    });
    let row = core.write(
        "account.move",
        json!({"terminal_id":terminal,"expect_generation":1,
        "to_account_id":target.id}),
    )["move"]
        .clone();
    assert_eq!(row["vendor_session_id"], *session);
    let moved = core.until("a settled move before the next input", |core| {
        let row = core.read("account.move.get", json!({"move_id":row["move_id"]}))["move"].clone();
        if row["state"] == "failed" {
            panic!("move failed: {row}");
        }
        (row["state"] == "done").then_some(row)
    });
    assert_eq!(moved["outcome"], "moved");
    assert_eq!(moved["to_account_id"], target.id);
    assert_eq!(core.tab(terminal)["generation"], 2);
}

fn rollout(home: &Path, session: &str) -> Vec<Value> {
    let mut folders = vec![home.join("sessions")];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .to_string_lossy()
                .ends_with(&format!("{session}.jsonl"))
            {
                return fs::read_to_string(path)
                    .unwrap()
                    .lines()
                    .filter_map(|row| serde_json::from_str(row).ok())
                    .collect();
            }
        }
    }
    Vec::new()
}

fn observe(client: Client, home: &Path) -> Option<u64> {
    match client {
        Claude => {
            let lines = fs::read_to_string(home.join("window")).unwrap_or_default();
            let windows: Vec<Value> = lines
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect();
            println!("Claude status window, percentage and input {windows:?}");
            windows.iter().rev().find_map(|row| row[0].as_u64())
        }
        Codex => {
            // The TUI file contains only UI events. Core turn traces go into the
            // configured diagnostics database. Print only the numeric limits.
            let db = rusqlite::Connection::open_with_flags(
                home.join("probe-log/logs_2.sqlite"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .ok()?;
            let mut query = db
                .prepare(
                    "SELECT feedback_log_body FROM logs
                WHERE target = 'codex_core::session::turn'
                  AND feedback_log_body LIKE '%post sampling token usage%' ORDER BY id",
                )
                .unwrap();
            let limits: Vec<u64> = query
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .filter_map(|line| {
                    let field = line.split_once("auto_compact_scope_limit=Some(")?.1;
                    field.split_once(')')?.0.parse().ok()
                })
                .collect();
            println!("Codex effective limits {limits:?}");
            limits.last().copied()
        }
    }
}

fn compacted(client: Client, home: &Path, session: &Value) -> bool {
    match client {
        Claude => {
            let events = fs::read_to_string(home.join("auto")).unwrap_or_default();
            let hooks: Vec<_> = events.lines().collect();
            assert!(
                hooks.is_empty() || hooks == ["PreCompact", "SessionStart"],
                "automatic compaction hooks {hooks:?}"
            );
            !hooks.is_empty()
        }
        Codex => {
            let rows = rollout(home, session.as_str().unwrap());
            let count = rows.iter().filter(|row| row["type"] == "compacted").count();
            assert_eq!(
                count,
                service().compactions(),
                "the rollout and service must agree"
            );
            assert!(count <= 1);
            count == 1
        }
    }
}

// The two runs see identical pressure until the first automatic compaction. A short
// user prompt after each answer lets the client decide whether to compact on input.
fn exercise(client: Client, case: Case, flag: bool) {
    let scratch = TempDir::new().unwrap();
    let path = scratch.path();
    service().reset();
    let mut core = launch_core(client, path, case == Case::Environment);
    let source = account(&mut core, client, "first", case == Case::Cap);
    let other = (case == Case::Move).then(|| account(&mut core, client, "second", false));
    let project = core.project("one");
    let mut allowed = vec![json!({"account_id":source.id,"spend_cap":null})];
    if let Some(target) = &other {
        allowed.push(json!({"account_id":target.id,"spend_cap":null}));
    }
    core.read(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
    );
    core.read(
        "account.project.set",
        json!({"project_id":project,"auto_move":false,"allowed":allowed}),
    );
    let first = flag.then_some(if case == Case::Cap { 500000 } else { 160000 });
    select(path, first);
    let mut request = json!({"project_id":project, "role":{"key":"worker","title":"Worker"},
        "client":client.account(),"account_id":source.id,"cwd":{"kind":"project"},"prompt":"ProbeOrigin"});
    if client == Claude {
        request["model"] = json!(if case == Case::Cap {
            "claude-sonnet-4-5"
        } else {
            "claude-sonnet-4-6[1m]"
        });
    }
    service().expect("ProbeOrigin", 1000);
    let started = core.write("agent.start", request);
    let mut terminal = started["terminal"]["id"].clone();
    let session = finished(&mut core, client, &terminal, &source, "ProbeOrigin", false);
    assert!(session.is_string());
    check_launch(path, &source, 1, first);
    let mut current = &source;
    let second = flag.then_some(300000);
    let mut origin = None;
    if matches!(case, Case::Resume | Case::Move) {
        origin = Some(observe(client, &source.home));
        select(path, second);
        service().expect("ProbeReturn", 1000);
        if let Some(target) = &other {
            move_account(&mut core, &terminal, target, &session);
            current = target;
            trust(&mut core, &terminal);
            send(&mut core, &terminal, "ProbeReturn");
        } else {
            let mut args = json!({"role_id":started["role"]["id"],"expect_generation":1});
            core.write("agent.stop", args.clone());
            args["session"] = json!("resume");
            args["prompt"] = json!("ProbeReturn");
            let resumed = core.write("agent.relaunch", args);
            assert_eq!(resumed["terminal"]["generation"], 2);
            terminal = resumed["terminal"]["id"].clone();
        }
        let resumed = finished(&mut core, client, &terminal, current, "ProbeReturn", true);
        assert_eq!(resumed, session);
        check_launch(path, current, 2, second);
        println!("Same verified session and origin in the resumed request");
    }
    let expected = match case {
        Case::Cap => {
            if client == Codex {
                180000
            } else {
                200000
            }
        }
        Case::Environment => 300000,
        _ if !flag => 400000,
        Case::New => 160000,
        Case::Resume | Case::Move => 300000,
    };
    let pressures: &[u64] = if case == Case::Cap {
        &[125000, 210000]
    } else {
        &[100000, 210000, 325000, 420000]
    };
    let mut crossing = None;
    for &tokens in pressures {
        let prompt = format!("ProbePressure{tokens}");
        service().expect(&prompt, tokens);
        send(&mut core, &terminal, &prompt);
        assert_eq!(
            finished(&mut core, client, &terminal, current, &prompt, false),
            session
        );
        let next = format!("ProbeNext{tokens}");
        service().expect(&next, 1000);
        send(&mut core, &terminal, &next);
        assert_eq!(
            finished(&mut core, client, &terminal, current, &next, false),
            session
        );
        let compacted = compacted(client, &current.home, &session);
        println!("pressure={tokens} effective_expected={expected} automatic={compacted}");
        if compacted {
            crossing = Some(tokens);
            break;
        }
    }
    let continued = "ProbeContinued";
    service().expect(continued, 1000);
    send(&mut core, &terminal, continued);
    assert_eq!(
        finished(&mut core, client, &terminal, current, continued, false),
        session
    );
    println!("continuation verified on {}", current.label);
    loopback::check_default(client, &source.home);
    if let Some(target) = &other {
        loopback::check_default(client, &target.home);
    }
    let observed = observe(client, &current.home);
    println!(
        "origin={origin:?} observed={observed:?} expected={expected} first_pressure={crossing:?}"
    );
    if let Some(initial) = origin {
        assert_eq!(
            initial,
            Some(first.unwrap_or(400000)),
            "initial effective window"
        );
    }
    assert_eq!(observed, Some(expected), "effective window after launch");
    assert_eq!(
        crossing,
        pressures.iter().copied().find(|&tokens| tokens >= expected),
        "first automatic compaction must separate the two thresholds"
    );
}

fn compare(client: Client, case: Case) {
    assert_eq!(std::env::var("CLIENT").unwrap(), client.command());
    let mut failed = Vec::new();
    for flag in [false, true] {
        println!("client={client:?} case={case:?} flag={flag}");
        // Keep the other arm's evidence even when one client launch fails.
        if std::panic::catch_unwind(|| exercise(client, case, flag)).is_err() {
            failed.push(flag);
        }
    }
    assert!(failed.is_empty(), "failed arms by flag presence {failed:?}");
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn claude_new() {
    compare(Claude, Case::New);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn claude_resume() {
    compare(Claude, Case::Resume);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn claude_move() {
    compare(Claude, Case::Move);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn claude_cap() {
    compare(Claude, Case::Cap);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn claude_environment() {
    compare(Claude, Case::Environment);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn codex_new() {
    compare(Codex, Case::New);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn codex_resume() {
    compare(Codex, Case::Resume);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn codex_move() {
    compare(Codex, Case::Move);
}

#[test]
#[ignore = "requires a pinned client and the isolated Linux workflow"]
fn codex_cap() {
    compare(Codex, Case::Cap);
}
