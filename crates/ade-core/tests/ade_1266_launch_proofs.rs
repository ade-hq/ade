//! Codex on the existing loopback provider. The ordinary account check runs before
//! installing the launcher or changing the pressure settings.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

#[path = "fixtures/ade_1266_loopback.rs"]
mod loopback;
#[allow(dead_code)]
#[path = "fixtures/real_client.rs"]
mod real_client;
use loopback::{Bench, Turn};

const ACCOUNT_LIMIT: u64 = 400000;
const PRESSURE: [u64; 4] = [100000, 210000, 325000, 420000];

// Retain the native executable that Core::start installed. ADE recognises the npm
// layout and has to bind the actual Codex process after exec, including on resume.
fn launcher(bench: &Bench, flagged: bool) -> PathBuf {
    let bin = bench.core.root.join("bin");
    let package = bin.join("node_modules/@openai/codex");
    let vendor = package.join("vendor/x86_64-unknown-linux-musl/bin/codex");
    fs::create_dir_all(vendor.parent().unwrap()).unwrap();
    fs::rename(bin.join("codex"), &vendor).unwrap();
    fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
    let script = package.join("bin/codex.js");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    let log = bench.core.root.join("launches");
    let body = format!(
        r#"#!/bin/bash
set -eu
vendor='{}'
if [[ ${{1-}} != --no-daemon ]]; then exec "$vendor" "$@"; fi
mode=new
for arg in "$@"; do
  case "$arg" in
    resume) mode=resume ;;
    model_auto_compact_token_limit=*) exit 41 ;;
  esac
done
value=none
if [[ {} == yes ]]; then
  value=160000
  if [[ $mode == resume ]]; then value=300000; fi
  set -- -c "model_auto_compact_token_limit=$value" "$@"
fi
printf '%s %s\n' "$mode" "$value" >> '{}'
exec "$vendor" "$@"
"#,
        vendor.display(),
        if flagged { "yes" } else { "no" },
        log.display()
    );
    fs::write(&script, body).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(script, bin.join("codex")).unwrap();
    log
}

fn check_launch(log: &Path, resume: bool, flag: bool) {
    let launches = fs::read_to_string(log).unwrap();
    let first = if flag { "new 160000" } else { "new none" };
    let mut expected = vec![first];
    if resume {
        expected.push(if flag { "resume 300000" } else { "resume none" });
    }
    println!("Launches {launches:?}");
    assert_eq!(launches.lines().collect::<Vec<_>>(), expected);
}

fn limits(bench: &Bench) -> Vec<u64> {
    // The TUI log has only UI events. Read just the core's post-sampling field
    // from this disposable home's diagnostic database. Never print log bodies.
    let db = rusqlite::Connection::open_with_flags(
        bench.home.join("probe-log/logs_2.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("Codex diagnostics database");
    let mut query = db
        .prepare(
            "SELECT feedback_log_body FROM logs
        WHERE target = 'codex_core::session::turn'
          AND feedback_log_body LIKE '%post sampling token usage%' ORDER BY id",
        )
        .unwrap();
    query
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .filter_map(|line| {
            let field = line.split_once("auto_compact_scope_limit=Some(")?.1;
            field.split_once(')')?.0.parse().ok()
        })
        .collect()
}

fn send(bench: &mut Bench, turn: &Turn, turns: &mut usize, prompt: &str) -> Vec<Value> {
    let id = &turn.started["terminal"]["id"];
    bench.core.types(id, prompt);
    bench.core.types(id, "\r");
    *turns += 1;
    let reply = bench.turn(turn.started.clone(), *turns);
    assert_eq!(reply.session, turn.session);
    let rows = bench.rollout(&reply.session);
    let completion = rows
        .iter()
        .rev()
        .find(|row| row["payload"]["type"] == "task_complete")
        .unwrap();
    assert!(completion["payload"]["error"].is_null(), "turn failed");
    rows
}

fn exercise(bench: &mut Bench, resume: bool, flag: bool) {
    let log = launcher(bench, flag);
    bench.own_settings(&format!(
        "model_context_window = 500000\n\
        model_auto_compact_token_limit = {ACCOUNT_LIMIT}\n\
        model_auto_compact_token_limit_scope = 'total'\n\
        model_post_turn_compact_threshold_percent = 0\n\
        log_dir = '{}'\n\
        [features]\nasync_compaction = false\n",
        bench.home.join("probe-log").display()
    ));
    let project = bench.core.project("one");
    let args = json!({"project_id": project, "role": {"key": "agent", "title": "Agent"},
        "client": "codex", "account_id": bench.account, "prompt": "Begin",
        "profile": {"permission": "full"}});
    let started = bench.core.write("agent.start", args);
    let initial = bench.turn(started, 1);
    assert_eq!(initial.rights["approval_policy"], "never");
    assert_eq!(
        initial.rights["sandbox_policy"]["type"],
        "danger-full-access"
    );
    check_launch(&log, false, flag);
    let mut turns = 1;
    let turn = if resume {
        let resumed = bench.again(&initial, "resume", 2);
        assert_eq!(resumed.session, initial.session);
        assert_eq!(resumed.started["terminal"]["generation"], 2);
        println!("Verified the same session on resume");
        turns = 2;
        resumed
    } else {
        initial
    };
    check_launch(&log, resume, flag);
    let expected = if !flag {
        ACCOUNT_LIMIT
    } else if resume {
        300000
    } else {
        160000
    };
    let mut crossing = None;
    for tokens in PRESSURE {
        let rows = send(bench, &turn, &mut turns, &format!("Pressure{tokens}"));
        let usage = rows
            .iter()
            .rev()
            .find_map(|row| row["payload"]["info"]["last_token_usage"]["input_tokens"].as_u64());
        assert_eq!(
            usage,
            Some(tokens),
            "the client must record the pressure response"
        );
        let next = send(bench, &turn, &mut turns, &format!("Next{tokens}"));
        let count = next.iter().filter(|row| row["type"] == "compacted").count();
        println!("pressure={tokens} compacted={count}");
        assert!(count <= 1);
        if count == 1 {
            crossing = Some(tokens);
            break;
        }
    }
    let after = send(bench, &turn, &mut turns, "Continue");
    assert!(
        after.iter().any(|row| row["type"] == "compacted"),
        "no automatic compaction"
    );
    assert!(
        bench
            .core
            .screen(&turn.started["terminal"]["id"])
            .contains("the stand-in's answer")
    );
    println!("Continuation verified in the same session");
    let config: toml::Table = fs::read_to_string(bench.home.join("config.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        config["model_auto_compact_token_limit"].as_integer(),
        Some(400000)
    );
    let seen = limits(bench);
    println!("Effective limits {seen:?}, first pressure {crossing:?}");
    assert_eq!(seen.last(), Some(&expected));
    if resume && flag {
        assert_eq!(seen.first(), Some(&160000));
    }
    assert_eq!(
        crossing,
        PRESSURE.into_iter().find(|&tokens| tokens >= expected)
    );
}

fn compare(resume: bool) {
    let mut failed = Vec::new();
    for flag in [false, true] {
        println!("resume={resume} flag={flag}");
        // Stop at the ordinary prerequisite if this provider no longer qualifies.
        let mut bench = Bench::start();
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            exercise(&mut bench, resume, flag)
        }))
        .is_err()
        {
            failed.push(flag);
        }
    }
    assert!(failed.is_empty(), "failed arms by flag presence {failed:?}");
}

#[test]
#[ignore = "requires the pinned Codex build and isolated Linux runner"]
fn codex_new() {
    compare(false);
}

#[test]
#[ignore = "requires the pinned Codex build and isolated Linux runner"]
fn codex_resume() {
    compare(true);
}
