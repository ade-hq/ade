//! ADE-423: the three writers of Claude Code hook entries (the launch overlay `settings`, the
//! compaction hooks and the notification settings file).
//!
//! On Linux and macOS they are compared with `hook_commands_unix.json`, which holds what the
//! writers produced before the Windows exec form existed. The Windows shape is built from a
//! platform value, so these tests cover it on every host. The status line is a string for a
//! shell and has its own tests (`status_line/tests.rs`).

use ade_platform::HostOs;
use serde_json::{Value, json};

use super::{add_compaction_hooks, settings};
use crate::notifications::claude_hooks;

const WINDOWS_PATH: &str = r"C:\Program Files\ade\bin\ade-core.exe";

fn reference() -> Vec<Value> {
    let file: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/claude/hook_commands_unix.json"
    ))
    .unwrap();
    file["cases"].as_array().unwrap().clone()
}

fn notification(os: HostOs, forwarder: &str) -> Value {
    json!({ "hooks": claude_hooks(os, forwarder) })
}

fn windows_entry(event: &str, extra: &[&str]) -> Value {
    let mut args = vec!["--ade-hook", "claude_hook", event];
    args.extend_from_slice(extra);
    json!({ "type": "command", "command": WINDOWS_PATH, "args": args })
}

#[test]
fn linux_and_macos_writers_equal_the_reference() {
    let cases = reference();
    assert_eq!(cases.len(), 2);
    for os in [HostOs::Linux, HostOs::Macos] {
        for case in &cases {
            let forwarder = case["forwarder"].as_str().unwrap();
            let owner = Some(&case["owner_line"]).filter(|line| !line.is_null());
            let mut launch = settings(os, forwarder, owner);
            assert_eq!(launch, case["settings"], "{os:?} {forwarder}");
            add_compaction_hooks(&mut launch, os, forwarder);
            assert_eq!(launch, case["compaction"], "{os:?} {forwarder} compaction");
            assert_eq!(
                notification(os, forwarder),
                case["notification"],
                "{os:?} {forwarder} notification"
            );
        }
    }
}

#[test]
fn windows_hooks_are_exec_form_entries_with_the_path_as_is() {
    let launch = settings(HostOs::Windows, WINDOWS_PATH, None);
    let hooks = launch["hooks"].as_object().unwrap();
    assert_eq!(hooks.len(), super::EVENTS.len());
    for (event, groups) in hooks {
        let groups = groups.as_array().unwrap();
        assert_eq!(groups.len(), 1, "{event}");
        assert_eq!(
            groups[0]["hooks"],
            json!([windows_entry(event, &[])]),
            "{event}"
        );
        assert_eq!(
            groups[0].get("matcher").is_some(),
            event == "SessionEnd",
            "{event}"
        );
    }
    assert_eq!(
        hooks["SessionEnd"][0]["matcher"],
        "clear|resume|fork|background"
    );
}

#[test]
fn windows_hooks_name_no_shell_and_carry_no_quote_mark() {
    let mut launch = settings(HostOs::Windows, WINDOWS_PATH, None);
    add_compaction_hooks(&mut launch, HostOs::Windows, WINDOWS_PATH);
    let mut entries = Vec::new();
    for groups in launch["hooks"].as_object().unwrap().values() {
        for group in groups.as_array().unwrap() {
            entries.extend(group["hooks"].as_array().unwrap().iter().cloned());
        }
    }
    // Eight events, plus the compact start group and PreCompact.
    assert_eq!(entries.len(), super::EVENTS.len() + 2);
    for entry in entries {
        assert_eq!(entry["type"], "command");
        assert_eq!(entry["command"], WINDOWS_PATH);
        assert!(entry.get("shell").is_none());
        let args = entry["args"].as_array().unwrap();
        assert_eq!(args[0], "--ade-hook");
        assert!(args.iter().all(|arg| !arg.as_str().unwrap().contains('"')));
    }
}

#[test]
fn windows_compaction_hooks_add_one_more_argument() {
    let mut launch = settings(HostOs::Windows, WINDOWS_PATH, None);
    add_compaction_hooks(&mut launch, HostOs::Windows, WINDOWS_PATH);
    let start = launch["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(start.len(), 2);
    assert_eq!(start[0]["matcher"], "startup|resume|clear");
    assert_eq!(start[1]["matcher"], "compact");
    assert_eq!(
        start[1]["hooks"],
        json!([windows_entry("SessionStart", &["compact"])])
    );
    assert_eq!(launch["hooks"]["PreCompact"][0]["matcher"], "auto|manual");
    assert_eq!(
        launch["hooks"]["PreCompact"][0]["hooks"],
        json!([windows_entry("PreCompact", &["compact"])])
    );
}

#[test]
fn windows_notification_hooks_are_exec_form_entries() {
    let document = notification(HostOs::Windows, WINDOWS_PATH);
    let hooks = document["hooks"].as_object().unwrap();
    assert_eq!(hooks.len(), 6);
    for (event, groups) in hooks {
        assert_eq!(
            groups,
            &json!([{ "hooks": [windows_entry(event, &[])] }]),
            "{event}"
        );
    }
}

#[test]
fn only_the_entry_shape_differs_between_windows_and_linux() {
    let linux = settings(HostOs::Linux, "/opt/ade/ade-core", None);
    let windows = settings(HostOs::Windows, WINDOWS_PATH, None);
    for (event, groups) in linux["hooks"].as_object().unwrap() {
        let mut linux_group = groups[0].clone();
        let mut windows_group = windows["hooks"][event][0].clone();
        linux_group["hooks"] = json!([]);
        windows_group["hooks"] = json!([]);
        assert_eq!(linux_group, windows_group, "{event}");
    }
}

#[test]
fn the_windows_status_line_is_the_first_way_until_the_launch_settles_it() {
    let owner = json!({"command": "echo owner", "padding": 3, "refreshInterval": 9});
    // A plain path: the first way, forward slashes and no quotes.
    let launch = settings(HostOs::Windows, r"C:\ade\ade-core.exe", Some(&owner));
    assert_eq!(
        launch["statusLine"],
        json!({
            "type": "command",
            "command": "C:/ade/ade-core.exe --ade-hook claude_statusline",
            "padding": 3,
            "refreshInterval": 9,
        })
    );
    // A path with a space is not plain: provisionally quoted, and `choose_status_line` replaces it
    // before the file is written.
    let launch = settings(HostOs::Windows, WINDOWS_PATH, Some(&owner));
    assert_eq!(
        launch["statusLine"]["command"],
        format!("\"{WINDOWS_PATH}\" --ade-hook claude_statusline")
    );
    assert_eq!(launch["statusLine"]["padding"], 3);
    assert_eq!(launch["statusLine"]["refreshInterval"], 9);
}
