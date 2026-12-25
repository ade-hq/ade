//! PROBE of ADE-741, never to be merged. It writes down what a managed dialogue and the hooks say,
//! and holds the hook of a permission request. Nothing of it acts without the stand's variables.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
};

use serde_json::{Value, json};

fn dir() -> Option<PathBuf> {
    std::env::var_os("ADE_PROBE_DIR").map(Into::into)
}

/// The vendor's build that the dialogue runs in place of the pinned package.
pub(crate) fn client() -> Option<PathBuf> {
    dir()?;
    std::env::var_os("ADE_CLAUDE").map(Into::into)
}

fn append(path: PathBuf, row: &Value) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(format!("{row}\n").as_bytes());
    }
}

/// `name`: the session of a dialogue, or the tab of a hook.
pub(crate) fn record(name: &str, kind: &str, value: &Value) {
    if let Some(dir) = dir() {
        let row = json!({"at": crate::supervisor::now(), "kind": kind, "value": value});
        append(dir.join(format!("{name}.jsonl")), &row);
    }
}

/// A line that the case wants written to the client, once.
pub(crate) fn command(session: &str) -> Option<String> {
    let path = dir()?.join(format!("{session}.command"));
    let command = fs::read_to_string(&path).ok()?;
    fs::remove_file(path).ok()?;
    Some(command)
}

/// Holds the answer of a permission request as long as the case says, then gives its answer.
#[cfg(feature = "test-loopback")]
pub(crate) fn hold() {
    let Some(root) = std::env::var_os(super::TEST_HOOK_ROOT).map(PathBuf::from) else {
        return;
    };
    let plan = fs::read_to_string(root.join("hold.json")).ok();
    let Some(plan) = plan.and_then(|plan| serde_json::from_str::<Value>(&plan).ok()) else {
        return;
    };
    let log = |what: &str| {
        let row = json!({"at": crate::supervisor::now(), "hold": what, "name": plan["name"]});
        append(root.join("hold.log"), &row);
    };
    log("begins");
    std::thread::sleep(std::time::Duration::from_millis(
        plan["ms"].as_u64().unwrap_or(0),
    ));
    log("ends");
    if !plan["answer"].is_null() {
        println!("{}", plan["answer"]);
    }
}
