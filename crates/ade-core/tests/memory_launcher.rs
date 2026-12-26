//! S11-d: the `ade-memory` entry of a launch and the launcher, through the real core binary started
//! as `<data>/bin/ade-memory`, against a fake `basic-memory` program and fake folders. The owner's
//! own Basic Memory is never started or read, and no vendor client is launched: each client is
//! played by a fake that does what the client does with its entry (starts `command` with the
//! entry's `env` over the launch environment).

#[path = "../../ade-memory/tests/support/mod.rs"]
mod support;

use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use ade_core::{
    claude::{LaunchAccount, LaunchPlan, LaunchRequest},
    wire::accounts::{AccountKind, ResolvedBy},
};
use ade_memory::{
    bundled::{self, BUNDLED_VERSION, Marker, create_workspace, lock_sha256},
    config::EnvMap,
    entry::{MemoryLaunch, Mode},
    launcher::install_launcher,
};
use ade_platform::Environment;
use serde_json::{Value, json};
use support::{FAKE_BM, Machine, write_script};

const CORE: &str = env!("CARGO_BIN_EXE_ade-core");
const SESSION: &str = "write idea hello world\nread idea\nsearch hello\nread missing\n";
const TERMINAL: &str = "01a254bc-f780-7001-8001-5eed00000001";
const ROLE: &str = "01a254bc-f780-7002-8002-5eed00000002";

fn install_runtime(machine: &Machine) {
    write_script(&bundled::runtime_program(&machine.data), FAKE_BM);
    let marker = Marker {
        version: BUNDLED_VERSION.to_owned(),
        lock_sha256: lock_sha256(),
    };
    fs::write(
        bundled::runtime_root(&machine.data).join("provisioned.json"),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
}

struct Setup {
    machine: Machine,
    launcher: PathBuf,
}

fn owner_setup() -> (Setup, MemoryLaunch) {
    let machine = Machine::new(Some("1.1.0"));
    machine.seed_config(&["ade-shop"], None);
    let launcher = install_launcher(&machine.data, Path::new(CORE)).unwrap();
    let launch = MemoryLaunch {
        mode: Mode::Owner {
            project: "ade-shop".into(),
        },
        launcher: launcher.clone(),
        model_network: Default::default(),
    };
    (Setup { machine, launcher }, launch)
}

fn bundled_setup(name: &str) -> (Setup, MemoryLaunch) {
    let machine = Machine::new(None);
    install_runtime(&machine);
    let launcher = install_launcher(&machine.data, Path::new(CORE)).unwrap();
    let workspace = create_workspace(&machine.data.join("memory").join(name), None).unwrap();
    let launch = MemoryLaunch {
        mode: Mode::Bundled { dir: workspace.dir },
        launcher: launcher.clone(),
        model_network: Default::default(),
    };
    (Setup { machine, launcher }, launch)
}

/// What a client does with an entry: start `command` with the launch's environment and the entry's
/// own `env` on top, send `input`, close stdin, return stdout.
fn start(
    setup: &Setup,
    command: &str,
    entry_env: &[(String, String)],
    netns: Option<Netns>,
    input: &str,
) -> String {
    assert_eq!(Path::new(command), setup.launcher);
    let mut env: EnvMap = setup.machine.env();
    for (name, value) in entry_env {
        env.insert(name.into(), value.into());
    }
    let mut cmd = match netns {
        None => Command::new(command),
        Some(Netns::User) => {
            let mut cmd = Command::new("unshare");
            cmd.args(["--net", "--map-root-user", command]);
            cmd
        }
        Some(Netns::Sudo) => {
            // sudo resets the environment, so the variables go through `env`, and the program
            // runs as the test's own user inside the new namespace.
            let mut cmd = Command::new("sudo");
            cmd.args(["-n", "env"]);
            for (name, value) in &env {
                let mut pair = name.clone();
                pair.push("=");
                pair.push(value);
                cmd.arg(pair);
            }
            cmd.args([
                "unshare",
                "--net",
                "--setuid",
                &id("-u"),
                "--setgid",
                &id("-g"),
                command,
            ]);
            cmd
        }
    };
    let mut child = cmd
        .env_clear()
        .envs(&env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child.wait().unwrap();
    out
}

fn id(flag: &str) -> String {
    let out = Command::new("id").arg(flag).output().unwrap().stdout;
    String::from_utf8(out).unwrap().trim().to_owned()
}

fn entry_of(server: &Value) -> (String, Vec<(String, String)>) {
    let env = server["env"]
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    (server["command"].as_str().unwrap().to_owned(), env)
}

/// The entry each client gets: Claude Code from the file passed with `--mcp-config`, Qwen Code from
/// `mcpServers` of its defaults file, Codex from the home's key plus the launch environment.
type Entry = (&'static str, String, Vec<(String, String)>);

fn per_client(launch: &MemoryLaunch) -> Vec<Entry> {
    let claude = entry_of(&launch.claude_mcp_config()["mcpServers"]["ade-memory"]);
    let qwen = entry_of(&launch.qwen_server());
    let codex = (launch.launcher.to_string_lossy().into_owned(), launch.env());
    vec![
        ("claude", claude.0, claude.1),
        ("qwen", qwen.0, qwen.1),
        ("codex", codex.0, codex.1),
    ]
}

#[test]
fn every_client_round_trips_a_note_in_both_modes() {
    if !support::posix() {
        return;
    }
    for (setup, launch) in [owner_setup(), bundled_setup("p1")] {
        for (client, command, env) in per_client(&launch) {
            let out = start(&setup, &command, &env, None, SESSION);
            // `ok`, the note, the search hit, and not found for a note nobody wrote.
            assert_eq!(out, "ok\nhello world\nidea\nnotfound\n", "{client}");
        }
    }
}

#[test]
fn inherited_basic_memory_variables_do_not_reach_the_server() {
    if !support::posix() {
        return;
    }
    let (setup, launch) = bundled_setup("p1");
    let (_, command, env) = per_client(&launch).remove(0);
    start(&setup, &command, &env, None, "read x\n");
    let runs = setup.machine.invocations();
    assert_eq!(runs.len(), 1);
    let names: Vec<&str> = runs[0]
        .env
        .keys()
        .map(String::as_str)
        .filter(|name| name.starts_with("BASIC_MEMORY_"))
        .collect();
    assert_eq!(
        names,
        [
            "BASIC_MEMORY_CONFIG_DIR",
            "BASIC_MEMORY_EXPLICIT_ROUTING",
            "BASIC_MEMORY_FORCE_LOCAL"
        ]
    );
    assert!(!runs[0].env.contains_key("BASIC_MEMORY_HOME"));
    assert_eq!(runs[0].args, "mcp --project memory");
}

#[test]
fn two_projects_cannot_read_each_others_notes_through_the_launcher() {
    if !support::posix() {
        return;
    }
    let (setup, first) = bundled_setup("p1");
    let second_ws = create_workspace(&setup.machine.data.join("memory").join("p2"), None).unwrap();
    let second = MemoryLaunch {
        mode: Mode::Bundled { dir: second_ws.dir },
        launcher: setup.launcher.clone(),
        model_network: Default::default(),
    };
    let (_, command, env_one) = per_client(&first).remove(0);
    let (_, _, env_two) = per_client(&second).remove(0);
    start(
        &setup,
        &command,
        &env_one,
        None,
        "write idea secret of one\n",
    );
    assert_eq!(
        start(
            &setup,
            &command,
            &env_two,
            None,
            "read idea\nsearch secret\n"
        ),
        "notfound\nnone\n"
    );
}

#[test]
fn without_its_variables_or_with_a_refused_config_the_entry_has_no_tools() {
    if !support::posix() {
        return;
    }
    let (setup, launch) = bundled_setup("p1");
    let handshake = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        "\n",
    );
    let command = launch.launcher.to_string_lossy().into_owned();
    let check = |out: String| {
        let replies: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 2, "{out}");
        assert_eq!(replies[1]["result"]["tools"], json!([]));
    };
    // A session outside ADE, or a project with memory off: no variable.
    check(start(&setup, &command, &[], None, handshake));
    // A config without `auto_update: false` is refused.
    let Mode::Bundled { dir } = &launch.mode else {
        unreachable!()
    };
    let config = dir.join("bm").join("config.json");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        text.replace("\"auto_update\": false", "\"auto_update\": true"),
    )
    .unwrap();
    check(start(&setup, &command, &launch.env(), None, handshake));
    assert!(
        setup.machine.invocations().is_empty(),
        "Basic Memory never started"
    );
}

#[derive(Clone, Copy)]
enum Netns {
    /// `unshare --net --map-root-user`, where unprivileged user namespaces are allowed.
    User,
    /// `sudo -n unshare --net` (Ubuntu 24.04 runners restrict user namespaces but allow sudo).
    Sudo,
}

/// Which way, if any, this machine runs a program in an empty network namespace.
fn empty_netns() -> Option<Netns> {
    let works = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    if works("unshare", &["--net", "--map-root-user", "true"]) {
        Some(Netns::User)
    } else if works("sudo", &["-n", "unshare", "--net", "true"]) {
        Some(Netns::Sudo)
    } else {
        None
    }
}

#[test]
fn in_an_empty_network_namespace_the_server_starts_writes_reads_and_searches() {
    if !support::posix() {
        return;
    }
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test needs Linux network namespaces");
        return;
    }
    let Some(netns) = empty_netns() else {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must be able to create a network namespace"
        );
        eprintln!("no network namespace here: skipped outside CI");
        ade_platform::fixture_fs::left_out("this host could not create an empty network namespace");
        return;
    };
    // The model is already in the runtime's cache, so the launcher forbids any connection.
    let (setup, launch) = bundled_setup("p1");
    support::install_model(&setup.machine.data);
    let (_, command, env) = per_client(&launch).remove(0);
    let out = start(&setup, &command, &env, Some(netns), SESSION);
    assert_eq!(out, "ok\nhello world\nidea\nnotfound\n");
    // The namespace contains the run (nothing could connect); the offline variables are the
    // evidence that the server was told never to try (lead-approved equivalent of a connection
    // trace): they reached the server process, with the cache it must read the model from.
    let runs = setup.machine.invocations();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].env["HF_HUB_OFFLINE"], "1");
    assert_eq!(
        runs[0].env["FASTEMBED_CACHE_PATH"],
        bundled::fastembed_cache(&setup.machine.data).to_string_lossy()
    );
}

fn claude_plan(root: &Path, prompt: Option<&str>) -> LaunchPlan {
    LaunchPlan::build(
        LaunchRequest {
            terminal_id: TERMINAL,
            role_id: ROLE,
            generation: 1,
            cwd: root,
            owner_home: root,
            account: &LaunchAccount {
                account_id: "01a254bc-f780-7003-8003-5eed00000003".into(),
                resolved_by: ResolvedBy::ClientDefault,
                kind: AccountKind::Subscription,
                program: root.join("claude"),
                home: None,
                client_version: Some("2.1.341 (Claude Code)".into()),
            },
            resume: None,
            model: None,
            effort: None,
            prompt,
            title: "Agent",
            forwarder: Path::new(CORE),
            generation_dir: &root.join("generation"),
        },
        Environment::new(),
        1_796_855_000_000,
    )
    .unwrap()
}

#[test]
fn a_claude_launch_gets_the_entry_before_the_prompt_and_his_server_name_wins() {
    if !support::posix() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let generation = root.path().join("generation");
    let (_, launch) = owner_setup();
    let mut plan = claude_plan(root.path(), Some("do the thing"));
    let attached = plan
        .attach_memory(&launch, &["basic-memory".to_owned()], &generation, None)
        .unwrap();
    assert_eq!(attached, ade_core::claude::MemoryAttach::Attached);
    let args: Vec<String> = plan
        .spec
        .args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let at = args.iter().position(|arg| arg == "--mcp-config").unwrap();
    assert_eq!(
        args[at + 1],
        generation.join("claude-mcp.json").to_string_lossy()
    );
    assert_eq!(args[args.len() - 2], "--");
    assert_eq!(args[args.len() - 1], "do the thing");
    assert!(at < args.len() - 2);
    let (name, file) = &plan.files[0];
    assert_eq!(name, Path::new("claude-mcp.json"));
    assert_eq!(
        file["mcpServers"]["ade-memory"]["env"]["ADE_MEMORY_PROJECT"],
        "ade-shop"
    );
    assert!(
        plan.recorded["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == "--mcp-config")
    );

    // His own server named `ade-memory` wins: ADE leaves its entry out.
    let mut plan = claude_plan(root.path(), None);
    let attached = plan
        .attach_memory(&launch, &["ade-memory".to_owned()], &generation, None)
        .unwrap();
    assert_eq!(attached, ade_core::claude::MemoryAttach::LeftOutOwnerName);
    assert!(plan.files.is_empty());
    assert!(
        !plan
            .spec
            .args
            .iter()
            .any(|arg| arg == OsStr::new("--mcp-config"))
    );
}
