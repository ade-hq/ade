use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

use serde_json::{Value, json};

fn example() -> Value {
    json!({
        "task": "sample-12",
        "kind": "research",
        "purpose": "work",
        "read_only": true,
        "commit": false,
        "branch": "sample/notes",
        "base": "main",
        "destination": "notes.txt",
        "base_rules": "Use local sources.",
        "area_rules": "Keep units.",
        "request": "  Compare «été» and 夏.\n$literal  ",
        "scope": "Charts",
        "acceptance": "List both labels."
    })
}

const RENDERED: &str = "task: sample-12
kind: research
purpose: work
read_only: true
commit: false
branch: sample/notes
base: main
destination: notes.txt
base_rules: Use local sources.
area_rules: Keep units.
request:   Compare «été» and 夏.
$literal  \n\
scope: Charts
acceptance: List both labels.
";

fn cli(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ade-core"));
    cmd.current_dir(dir)
        .env_remove("ADE_ROLE_ID")
        .env_remove("ADE_CONTROL_FILE")
        .arg("--ade-cli");
    cmd
}

fn pipe(dir: &Path, action: &str, input: &[u8]) -> Output {
    let mut child = cli(dir)
        .env("ADE_ROLE_ID", "no-control-file")
        .args(["task", "brief", action, "--file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn renders_and_lints_explicit_inputs_before_selecting_an_identity() {
    let dir = tempfile::tempdir().unwrap();
    let input = serde_json::to_vec(&example()).unwrap();
    fs::write(dir.path().join("local input.json"), &input).unwrap();
    for (action, expected) in [("render", RENDERED), ("lint", "")] {
        let mut file = cli(dir.path());
        file.args(["task", "brief", action, "--file", "local input.json"]);
        for output in [
            file.output().unwrap(),
            file.env("ADE_CONTROL_FILE", "absent").output().unwrap(),
            pipe(dir.path(), action, &input),
        ] {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, expected.as_bytes());
            assert!(output.stderr.is_empty());
        }
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(
        fs::read(dir.path().join("local input.json")).unwrap(),
        input
    );
}

fn usage(output: Output, field: &str) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(field), "{error}");
    assert!(!error.contains("$literal"));
}

#[test]
fn invalid_input_never_prints_a_partial_brief() {
    let dir = tempfile::tempdir().unwrap();
    let mut conflict = example();
    conflict["commit"] = json!(true);
    let mut missing = example();
    missing.as_object_mut().unwrap().remove("acceptance");
    for action in ["render", "lint"] {
        for (input, field) in [
            (vec![0xff], "UTF-8"),
            (serde_json::to_vec(&conflict).unwrap(), "commit"),
            (serde_json::to_vec(&missing).unwrap(), "acceptance"),
        ] {
            usage(pipe(dir.path(), action, &input), field);
        }
    }
}

#[test]
fn escaped_input_can_exceed_the_rendered_limit_but_the_output_cannot() {
    let dir = tempfile::tempdir().unwrap();
    let mut input = example();
    let request = input["request"].as_str().unwrap();
    let mut text = format!("{request}{}", "\t".repeat(65_536 - RENDERED.len()));
    let file = dir.path().join("escaped.json");
    let mut cmd = cli(dir.path());
    cmd.args(["task", "brief", "render", "--file"]).arg(&file);
    input["request"] = json!(text);
    let encoded = serde_json::to_vec(&input).unwrap();
    assert!(encoded.len() > 65_536);
    fs::write(&file, encoded).unwrap();
    let rendered = cmd.output().unwrap();
    assert!(rendered.status.success());
    assert_eq!(rendered.stdout.len(), 65_536);
    assert!(
        rendered
            .stdout
            .ends_with(b"acceptance: List both labels.\n")
    );

    text.push('x');
    input["request"] = json!(text);
    fs::write(&file, serde_json::to_vec(&input).unwrap()).unwrap();
    usage(cmd.output().unwrap(), "brief");
}

#[test]
fn offline_syntax_requires_an_explicit_input_and_no_session() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["task", "brief", "render"][..],
        &["task", "brief", "lint", "--file", ""],
        &["task", "brief", "send", "--file", "-"],
        &["task", "brief", "lint", "--file", "missing.json"],
        &[
            "task",
            "brief",
            "render",
            "--file",
            "-",
            "--session",
            "test",
        ],
        &["--session", "test", "task", "brief", "lint", "--file", "-"],
    ] {
        usage(cli(dir.path()).args(args).output().unwrap(), "usage");
    }
    let help = cli(dir.path()).arg("--help").output().unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.contains("task brief render --file FILE"));
    assert!(text.contains("task brief lint --file FILE"));
}
