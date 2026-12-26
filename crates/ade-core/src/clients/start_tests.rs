//! npm's folder on Windows, built from files: these rules run on every system. The last two tests
//! start stand-ins and run on Windows alone.

use std::{
    fs,
    sync::Arc,
    time::{Duration, Instant},
};

use ade_platform::{
    OutputEnd, PlatformConfig, PtyOutput, PtySize, Settled, Signal, process_program,
};

use super::*;
use crate::homes::codex_process::{self, Procs, Recorded, Shape};

pub(crate) const NODE_LINE: &str = "#!/usr/bin/env node\n";
const CODEX: AccountClient = AccountClient::Codex;
const CLAUDE: AccountClient = AccountClient::ClaudeCode;
const QWEN: AccountClient = AccountClient::QwenCode;

/// A folder with a space and Cyrillic letters, as a user's own can have.
pub(crate) struct Prefix {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Prefix {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Мои программы");
        fs::create_dir(&root).unwrap();
        Self { _dir: dir, root }
    }

    pub(crate) fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let mut path = self.root.clone();
        path.extend(name.split('/'));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    /// npm's command file. It ends with 9, so a start through it shows.
    pub(crate) fn launcher(&self, folder: &str, client: AccountClient) -> PathBuf {
        self.file(
            &format!("{folder}/{}.cmd", client.program()),
            "@echo off\r\nexit /b 9\r\n",
        )
    }

    /// The command file and its package, whose command is the file `bin` with `text`.
    pub(crate) fn install(
        &self,
        folder: &str,
        client: AccountClient,
        bin: &str,
        text: impl AsRef<[u8]>,
    ) -> (PathBuf, PathBuf) {
        let name = client.definition().npm_package.unwrap();
        let package = format!("{folder}/node_modules/{name}");
        self.file(
            &format!("{package}/package.json"),
            serde_json::json!({"name": name, "bin": {client.program(): bin}}).to_string(),
        );
        let target = self.file(&format!("{package}/{bin}"), text);
        (self.launcher(folder, client), target)
    }
}

fn no_node() -> Option<PathBuf> {
    None
}

#[test]
fn an_npm_client_starts_with_node_and_the_script_its_package_names() {
    let prefix = Prefix::new();
    let node = || Some(PathBuf::from("/node/node.exe"));
    for (client, bin) in [(CODEX, "bin/codex.js"), (QWEN, "cli-entry.js")] {
        let (launcher, script) = prefix.install("npm", client, bin, NODE_LINE);
        assert_eq!(
            start(client, &launcher, &node),
            Ok(Some((
                PathBuf::from("/node/node.exe"),
                vec![script.clone().into()]
            )))
        );
        assert_eq!(super::script(client, &launcher), Some(script));
        assert_eq!(start(client, &launcher, &no_node), Err(Problem::Node));
    }
    // nvm for Windows and npm's own default without a prefix: Node is in the same folder.
    let beside = prefix.file("npm/node.exe", "MZ");
    let launcher = prefix.root.join("npm").join("codex.cmd");
    let (program, _) = start(CODEX, &launcher, &node).unwrap().unwrap();
    assert_eq!(program, beside);
}

#[test]
fn a_native_program_in_the_package_starts_without_node() {
    let prefix = Prefix::new();
    let (launcher, program) = prefix.install("npm", CLAUDE, "bin/claude.exe", b"MZ\x90\x00");
    assert_eq!(
        start(CLAUDE, &launcher, &no_node),
        Ok(Some((program, Vec::new())))
    );
    assert_eq!(super::script(CLAUDE, &launcher), None);
}

#[test]
fn a_broken_package_is_named_and_a_foreign_command_file_is_not_npms() {
    let prefix = Prefix::new();
    let node = || Some(PathBuf::from("/node/node.exe"));
    // The text in place of Claude Code's program until its install script has run.
    let (launcher, _) = prefix.install(
        "stub",
        CLAUDE,
        "bin/claude.exe",
        "echo \"Error: claude native binary not installed.\" >&2\n",
    );
    assert_eq!(start(CLAUDE, &launcher, &node), Err(Problem::Package));

    let (launcher, script) = prefix.install("half", CODEX, "bin/codex.js", NODE_LINE);
    fs::remove_file(&script).unwrap();
    assert_eq!(start(CODEX, &launcher, &node), Err(Problem::Package));
    let package = script.parent().unwrap().parent().unwrap();
    let manifest = package.join("package.json");
    // A file that is there, so only the check of the path keeps it from starting.
    fs::write(package.with_file_name("codex.js"), NODE_LINE).unwrap();
    for text in [
        "{",
        "{}",
        r#"{"name": "@openai/codex"}"#,
        r#"{"name": "@openai/codex", "bin": {"other": "bin/codex.js"}}"#,
        r#"{"name": "@openai/codex", "bin": {"codex": "../codex.js"}}"#,
        r#"{"name": "codex", "bin": {"codex": "bin/codex.js"}}"#,
    ] {
        fs::write(&script, NODE_LINE).unwrap();
        fs::write(&manifest, text).unwrap();
        assert_eq!(
            start(CODEX, &launcher, &node),
            Err(Problem::Package),
            "{text}"
        );
    }
    fs::remove_file(&manifest).unwrap();
    assert_eq!(start(CODEX, &launcher, &node), Err(Problem::Package));

    for outside in [
        "../codex.js",
        r"bin\..\..\codex.js",
        "C:/codex.js",
        "C:codex.js",
    ] {
        assert_eq!(inside(package, outside), None, "{outside}");
    }
    assert_eq!(inside(package, "./bin/codex.js"), Some(script));

    // pnpm, Yarn and Volta: no package beside the command file.
    let foreign = prefix.launcher("pnpm", CODEX);
    assert_eq!(start(CODEX, &foreign, &node), Ok(None));
}

#[test]
fn only_a_script_for_node_counts() {
    for (head, args) in [
        ("#!/usr/bin/env node\n", Some(vec![])),
        ("#!/usr/bin/env node\r\nrest", Some(vec![])),
        ("#!/usr/local/bin/node", Some(vec![])),
        (
            "#!/usr/bin/env -S node --no-warnings --x=1\n",
            Some(vec!["--no-warnings", "--x=1"]),
        ),
        ("#!/bin/sh\n", None),
        ("#!/usr/bin/env\n", None),
        ("console.log(1)\n", None),
        ("", None),
    ] {
        assert_eq!(
            node_args(head.as_bytes()),
            args.map(|args| args.into_iter().map(OsString::from).collect::<Vec<_>>()),
            "{head:?}"
        );
    }
}

#[test]
fn a_program_wins_over_a_command_file_and_the_choice_is_one_that_starts() {
    let prefix = Prefix::new();
    let node = || Some(PathBuf::from("/node/node.exe"));
    let (npm, _) = prefix.install("npm", CODEX, "bin/codex.js", NODE_LINE);
    let foreign = prefix.launcher("pnpm", CODEX);
    let on_path = prefix.file("late/codex.exe", "MZ");
    let vendor = prefix.file("vendor/codex.exe", "MZ");
    let choice = |found: &[&PathBuf], vendor: Option<&PathBuf>| {
        let found: Vec<PathBuf> = found.iter().map(|&path| path.clone()).collect();
        choose(CODEX, &found, vendor.map(PathBuf::as_path), &node)
    };
    assert_eq!(
        choice(&[&npm, &on_path], Some(&vendor)),
        Ok(on_path.clone())
    );
    assert_eq!(choice(&[&npm], Some(&vendor)), Ok(vendor.clone()));
    assert_eq!(choice(&[], Some(&vendor)), Ok(vendor));
    assert_eq!(choice(&[&foreign, &npm], None), Ok(npm.clone()));
    // Found, and nothing can start: the first one is named.
    assert_eq!(choice(&[&foreign], None), Err(Some(foreign)));
    assert_eq!(choice(&[], None), Err(None));
    assert_eq!(
        choose(CODEX, std::slice::from_ref(&npm), None, &no_node),
        Err(Some(npm))
    );
}

#[test]
fn qwens_own_command_file_starts_as_before() {
    let prefix = Prefix::new();
    let vendor = prefix.launcher("qwen-code/bin", QWEN);
    // Off PATH, and on PATH in another letter case.
    assert_eq!(
        choose(QWEN, &[], Some(&vendor), &no_node),
        Ok(vendor.clone())
    );
    let typed = PathBuf::from(vendor.to_str().unwrap().replace("qwen.cmd", "QWEN.CMD"));
    assert_eq!(
        choose(QWEN, std::slice::from_ref(&typed), Some(&vendor), &no_node),
        Ok(typed)
    );
    // The npm package that is on PATH and can start comes first.
    let (npm, _) = prefix.install("npm", QWEN, "cli-entry.js", NODE_LINE);
    let node = || Some(PathBuf::from("/node/node.exe"));
    assert_eq!(
        choose(QWEN, std::slice::from_ref(&npm), Some(&vendor), &node),
        Ok(npm)
    );
}

/// The folder of Qwen Code's own installer: its command file is in `bin`, Node and the script beside.
#[test]
fn qwens_own_installer_starts_with_its_node_and_script() {
    let prefix = Prefix::new();
    let vendor = prefix.launcher("qwen-code/bin", QWEN);
    assert_eq!(start(QWEN, &vendor, &no_node), Ok(None));
    let node = prefix.file("qwen-code/node/node.exe", "MZ");
    assert_eq!(start(QWEN, &vendor, &no_node), Ok(None));
    let script = prefix.file("qwen-code/lib/cli-entry.js", NODE_LINE);
    assert_eq!(
        start(QWEN, &vendor, &no_node),
        Ok(Some((node, vec![script.into()])))
    );
    // The same files say nothing about another client or a command file in another folder.
    let codex = prefix.launcher("qwen-code/bin", CODEX);
    assert_eq!(start(CODEX, &codex, &no_node), Ok(None));
    let shim = prefix.launcher("qwen-code/shims", QWEN);
    assert_eq!(start(QWEN, &shim, &no_node), Ok(None));
}

/// Windows opens the folder in any letter case, and PATH may spell it so.
#[test]
fn qwens_own_installer_is_known_in_any_letter_case() {
    let prefix = Prefix::new();
    let vendor = prefix.launcher("qwen-code/BIN", QWEN);
    let node = prefix.file("qwen-code/node/node.exe", "MZ");
    let script = prefix.file("qwen-code/lib/cli-entry.js", NODE_LINE);
    assert_eq!(
        start(QWEN, &vendor, &no_node),
        Ok(Some((node, vec![script.into()])))
    );
}

#[test]
fn a_command_file_counts_as_its_client() {
    for (name, client) in [
        ("codex", Some(CODEX)),
        ("Codex.EXE", Some(CODEX)),
        ("codex.cmd", Some(CODEX)),
        ("codex.BAT", Some(CODEX)),
        ("codex.com", Some(CODEX)),
        ("claude.cmd", Some(CLAUDE)),
        ("qwen.cmd", Some(QWEN)),
        ("node.exe", None),
        ("codex.js", None),
    ] {
        assert_eq!(
            AccountClient::from_program(&Path::new("folder").join(name)),
            client,
            "{name}"
        );
    }
}

#[test]
fn codex_behind_npms_command_file_is_its_native_program() {
    let prefix = Prefix::new();
    let (launcher, script) = prefix.install("npm", CODEX, "bin/codex.js", NODE_LINE);
    let windows = Some(("@openai/codex-win32-x64", "x86_64-pc-windows-msvc"));
    assert_eq!(
        codex_process::shape_for(&launcher, windows),
        Shape::Unresolved
    );
    let native = prefix.file(
        "npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe",
        "MZ",
    );
    let expected = Shape::NpmLauncher(native.canonicalize().unwrap());
    assert_eq!(codex_process::shape_for(&launcher, windows), expected);
    assert_eq!(codex_process::shape_for(&script, windows), expected);
    // Never the command file itself, which no process runs.
    assert_eq!(
        codex_process::shape_for(&prefix.launcher("pnpm", CODEX), windows),
        Shape::Unresolved
    );
}

const RUNNING: &str = "ADE_TEST_START_RUNNING";
const NATIVE: &str = "ADE_TEST_START_NATIVE";
const RECORD: &str = "ADE_TEST_START_RECORD";
const NATIVE_RECORD: &str = "ADE_TEST_START_NATIVE_RECORD";
const WAIT: Duration = Duration::from_secs(30);
/// What `cmd.exe` would expand, split or refuse.
const ARGS: [&str; 6] = [
    r#"notify=["C:\\a b\\ade.exe","--flag"]"#,
    "100% %PATH% wow!",
    "a&b|c",
    "два слова",
    "",
    r"C:\dir with space\",
];

/// Plays the native client: this test binary under the client's path. It writes down its arguments
/// or runs while a file exists, whichever file the environment names. An ordinary run of the tests
/// names neither.
#[test]
fn stand_in() {
    if let Some(record) = std::env::var_os(NATIVE_RECORD) {
        let args: Vec<String> = std::env::args().skip(1).collect();
        fs::write(record, serde_json::to_vec(&args).unwrap()).unwrap();
    }
    let Some(running) = std::env::var_os(RUNNING).map(PathBuf::from) else {
        return;
    };
    let deadline = Instant::now() + 2 * WAIT;
    while running.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct Quiet;

impl PtyOutput for Quiet {
    fn bytes(&self, _: &[u8]) {}
    fn settled(&self, _: Settled) {}
    fn closed(&self, _: OutputEnd) {}
}

/// The real platform, with this process's environment and `folder` first on PATH.
fn native(prefix: &Prefix, suffix: &str) -> (Platform, Environment) {
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(prefix.root.join("ade")),
        instance_suffix: Some(suffix.into()),
        ..Default::default()
    })
    .unwrap();
    let mut env = Environment::new();
    for (name, value) in std::env::vars_os() {
        env.set(name, value);
    }
    let old = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(prefix.root.join("npm")).chain(std::env::split_paths(&old));
    env.set("PATH", std::env::join_paths(dirs).unwrap());
    // No client of the machine itself.
    env.set("LOCALAPPDATA", prefix.root.join("local"));
    (platform, env)
}

fn spec(program: &Path, prefix: &Prefix, env: Environment) -> LaunchSpec {
    LaunchSpec {
        program: program.to_owned(),
        args: ARGS.map(OsString::from).into(),
        cwd: prefix.root.clone(),
        env,
        tag: "client-start-test".into(),
        sandbox: None,
    }
}

fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Found on PATH, started in a terminal by the machine's Node, recognised, stopped. The script does
/// what Codex's launcher does: it starts the native program as its child.
#[test]
fn an_npm_stand_in_for_codex_starts_is_recognised_and_stops_on_windows() {
    if host_os() != HostOs::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let prefix = Prefix::new();
    let script = format!(
        r#"{NODE_LINE}
const {{ spawn }} = require("node:child_process");
const {{ renameSync, writeFileSync }} = require("node:fs");
const record = process.env.{RECORD};
writeFileSync(record + ".part", JSON.stringify(process.argv.slice(2)));
renameSync(record + ".part", record);
spawn(process.env.{NATIVE}, ["--exact", "clients::start::tests::stand_in"], {{ stdio: "inherit" }})
  .on("exit", (code) => process.exit(code ?? 1));
"#
    );
    let (launcher, _) = prefix.install("npm", CODEX, "bin/codex.js", script);
    let (package, triple) = codex_process::platform_package().unwrap();
    let codex = prefix.file(
        &format!(
            "npm/node_modules/@openai/codex/node_modules/{package}/vendor/{triple}/bin/codex.exe"
        ),
        "",
    );
    fs::copy(std::env::current_exe().unwrap(), &codex).unwrap();
    // Windows examines a new program at its first start, which must not use up the 5 s of the poll.
    let first = std::process::Command::new(&codex)
        .args(["--exact", "clients::start::tests::stand_in"])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(first.success());
    let running = prefix.file("running", "");
    let record = prefix.root.join("arguments.json");

    let (platform, mut env) = native(&prefix, "npmcodex");
    env.set(RUNNING, &running);
    env.set(NATIVE, &codex);
    env.set(RECORD, &record);
    assert_eq!(find(&platform, CODEX, &env), Ok(launcher.clone()));

    let spec = spec(&launcher, &prefix, env);
    let size = PtySize::new(80, 24, 0, 0).unwrap();
    // The guard of command files is as strict as before.
    let refused = platform.pty.spawn(&spec, size, Arc::new(Quiet));
    assert_eq!(
        refused.err().map(|error| error.code()),
        Some("invalid_input")
    );

    let started = expand(&platform, &spec).unwrap();
    let child = platform.pty.spawn(&started, size, Arc::new(Quiet)).unwrap();
    let root = child.tree.identity().pid;
    let program = process_program(root).unwrap();
    assert_eq!(
        program.file_name().unwrap().to_ascii_lowercase(),
        "node.exe"
    );
    let Recorded::Native(client) = codex_process::record_at_launch(root, &launcher) else {
        panic!("the stand-in was not recognised as Codex");
    };
    assert_eq!(
        codex_process::parent_of(client.pid).map(|parent| parent.pid),
        Some(root)
    );
    eventually("no arguments from the script", || record.exists());
    let args: Vec<String> = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    assert_eq!(args, ARGS);

    assert!(codex_process::ProcProcs.runs(client));
    child
        .tree
        .stop(Signal::Terminate, Duration::from_millis(200))
        .unwrap();
    eventually("the stand-in still runs after the stop", || {
        !codex_process::ProcProcs.runs(client)
    });
}

/// The two other packages, through the version probe's own path: a script of Node's and a native
/// program. Each command file would end with 9.
#[test]
fn npm_stand_ins_for_qwen_and_claude_start_without_cmd_on_windows() {
    if host_os() != HostOs::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let prefix = Prefix::new();
    let (qwen, _) = prefix.install(
        "npm",
        QWEN,
        "cli-entry.js",
        format!("{NODE_LINE}process.stdout.write(JSON.stringify(process.argv.slice(2)));\n"),
    );
    let (claude, program) = prefix.install("npm", CLAUDE, "bin/claude.exe", "");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let (platform, env) = native(&prefix, "npmothers");
    let run = |spec: &LaunchSpec| {
        crate::accounts::probe::capture_vendor_output(&platform, spec, WAIT, 64 * 1024).unwrap()
    };

    assert_eq!(find(&platform, QWEN, &env), Ok(qwen.clone()));
    let (code, output) = run(&spec(&qwen, &prefix, env.clone()));
    assert_eq!(code, Some(0));
    let args: Vec<String> = serde_json::from_slice(&output).unwrap();
    assert_eq!(args, ARGS);

    let mut env = env;
    let record = prefix.root.join("arguments.json");
    env.set(NATIVE_RECORD, &record);
    assert_eq!(find(&platform, CLAUDE, &env), Ok(claude.clone()));
    let mut native = spec(&claude, &prefix, env);
    // The test program reads the first two; to it the others are names of tests that do not exist.
    let args = [&["--exact", "clients::start::tests::stand_in"][..], &ARGS].concat();
    native.args = args.iter().map(OsString::from).collect();
    assert_eq!(expand(&platform, &native).unwrap().program, program);
    assert_eq!(run(&native).0, Some(0));
    let got: Vec<String> = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    assert_eq!(got, args);
}

/// Quotes, line breaks, Cyrillic letters and what `cmd.exe` would expand, as a person can type them
/// into a role's introduction.
const TEXT: &str =
    "Ты единственный агент \"проекта\".\n\n- `ade context`: 100% %PATH% wow!\r\nC:\\dir\\";

/// The introduction (adapters.md 4.6) reaches every client that Windows finds as a command file.
#[test]
fn an_introduction_arrives_unchanged_through_command_files_on_windows() {
    if host_os() != HostOs::Windows {
        ade_platform::fixture_fs::left_out("the test checks native Windows behavior");
        return;
    }
    let prefix = Prefix::new();
    let print =
        format!("{NODE_LINE}process.stdout.write(JSON.stringify(process.argv.slice(2)));\n");
    let (codex, _) = prefix.install("npm", CODEX, "bin/codex.js", &print);
    let (qwen, _) = prefix.install("npm", QWEN, "cli-entry.js", &print);
    let own = prefix.launcher("qwen-code/bin", QWEN);
    prefix.file("qwen-code/lib/cli-entry.js", &print);
    let (claude, program) = prefix.install("npm", CLAUDE, "bin/claude.exe", "");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let (platform, env) = native(&prefix, "introduction");
    let node = prefix.file("qwen-code/node/node.exe", "");
    fs::copy(node_on_path(&platform, &env).unwrap(), node).unwrap();
    let run = |spec: &LaunchSpec| {
        crate::accounts::probe::capture_vendor_output(&platform, spec, WAIT, 64 * 1024).unwrap()
    };

    let joined = format!("--append-system-prompt={TEXT}");
    let toml = format!(
        "developer_instructions={}",
        toml::Value::String(TEXT.into())
    );
    for (launcher, args) in [
        (&codex, vec!["-c", &toml]),
        (&qwen, vec![&joined]),
        (&own, vec![&joined]),
    ] {
        let mut spec = spec(launcher, &prefix, env.clone());
        spec.args = args.iter().map(OsString::from).collect();
        let (code, output) = run(&spec);
        assert_eq!(code, Some(0), "{}", launcher.display());
        let got: Vec<String> = serde_json::from_slice(&output).unwrap();
        assert_eq!(got, args, "{}", launcher.display());
    }

    let mut env = env;
    let record = prefix.root.join("arguments.json");
    env.set(NATIVE_RECORD, &record);
    let mut native = spec(&claude, &prefix, env);
    let args = [
        "--exact",
        "clients::start::tests::stand_in",
        // The test program takes no options of the client's, so the text stands alone.
        TEXT,
    ];
    native.args = args.iter().map(OsString::from).collect();
    assert_eq!(run(&native).0, Some(0));
    let got: Vec<String> = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    assert_eq!(got, args);
}
