use super::approvals::{complete_open, decision, pending, project};
use super::*;

fn cli() -> &'static Path {
    Path::new(CORE)
}

pub(super) fn start_core<'a>(root: &'a Root, fault: Option<&str>) -> Core<'a> {
    let home = root.temp.path().join("fixture-home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = home.join("fixture.mjs");
    fs::write(&script, include_str!("claude/cli-writes.mjs")).unwrap();
    let node = result(Command::new("which").arg("node"), 0);
    let node = String::from_utf8(node.stdout).unwrap();
    for vendor in ["claude", "codex"] {
        let client = bin.join(vendor);
        fs::write(
            &client,
            format!(
                "#!/bin/sh\nexport ADE_CT5_VENDOR={vendor}\nexec {:?} {:?} \"$@\"\n",
                node.trim(),
                script
            ),
        )
        .unwrap();
        ade_platform::fixture_fs::set_file_mode(&client, 0o700).unwrap();
    }
    let profile = "export PATH=\"$HOME/bin:$PATH\"\n";
    for name in [".bash_profile", ".bashrc", ".profile"] {
        fs::write(home.join(name), profile).unwrap();
    }

    let mut command = root.core_command(cli());
    command
        .env("HOME", &home)
        .env(
            "PATH",
            std::env::join_paths([bin, "/usr/bin".into(), "/bin".into()]).unwrap(),
        )
        .env("ADE_CT5_FIXTURE", root.temp.path());
    if let Some(fault) = fault {
        command.env("ADE_TEST_CREATE_FAULT", fault);
    }
    Core {
        root,
        child: command.spawn().unwrap(),
    }
}

pub(super) fn prepare(root: &Root, owner: &mut Owner) -> (PathBuf, Value, String, PathBuf) {
    let (repo, project_id) = project(root, owner, "alpha");
    owner.call(
        "project.set_agent_mode",
        json!({"project_id":project_id,"mode":"team"}),
        None,
    );
    let home = root.temp.path().join("account");
    fs::create_dir_all(&home).unwrap();
    let account = owner.call(
        "account.register",
        json!({"client":"claude_code","kind":"subscription","path":home,"label":"Fixture"}),
        Some(Uuid::now_v7()),
    )["account"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    owner.call(
        "control.overage.set",
        json!({"project_id":project_id,"account_id":account,"allowed":true}),
        None,
    );
    let brief = root.temp.path().join("brief.txt");
    fs::write(&brief, "fixture brief\n").unwrap();
    (repo, project_id, account, brief)
}

pub(super) fn start_owner(
    owner: &mut Owner,
    project: &Value,
    account: &str,
    name: &str,
    set: &str,
) -> Value {
    owner.call(
        "agent.start",
        json!({
            "project_id":project, "role":{"key":name,"title":name},"client":"claude_code",
            "account_id":account,"cwd":{"kind":"project"},"control":{"set":set}
        }),
        Some(Uuid::now_v7()),
    )
}

pub(super) fn send(root: &Root, name: &str, args: &[&str]) {
    let request = root.temp.path().join(format!("{name}.request"));
    let temp = request.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(args).unwrap()).unwrap();
    fs::rename(temp, request).unwrap();
}

pub(super) fn answer(root: &Root, name: &str) -> Value {
    let answer = root.temp.path().join(format!("{name}.answer"));
    let bytes = poll(|| fs::read(&answer).ok());
    fs::remove_file(answer).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn cli_tab(root: &Root, name: &str, args: &[&str], code: i32) -> Value {
    send(root, name, args);
    let reply = answer(root, name);
    assert_eq!(reply["status"], code, "{args:?}: {reply}");
    let output = if code == 0 { "stdout" } else { "stderr" };
    serde_json::from_str(reply[output].as_str().unwrap().lines().last().unwrap()).unwrap()
}

#[test]
fn lead_tab_writes_worker_tab_refuses_and_named_reap_leaves_other_roles() {
    if !waiting::in_delegated_scope(
        "writes::lead_tab_writes_worker_tab_refuses_and_named_reap_leaves_other_roles",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project, account, brief) = prepare(&root, &mut owner);
    let brief = brief.to_str().unwrap();
    start_owner(&mut owner, &project, &account, "lead", "lead");

    let tree = cli_tab(&root, "lead", &["worktree", "create", "task", "--json"], 0);
    assert_eq!(tree["base_ref"], "main");
    assert_eq!(tree["worktree"]["base_commit"], tree["worktree"]["head"]);
    let path = tree["worktree"]["path"].as_str().unwrap();
    assert_ne!(Path::new(path), repo);
    let launched = cli_tab(
        &root,
        "lead",
        &[
            "role",
            "start",
            "worker",
            "--worktree",
            "task",
            "--client",
            "claude_code",
            "--account",
            "Fixture",
            "--brief",
            brief,
            "--json",
        ],
        0,
    );
    assert_eq!(
        launched["role"]["control"]["launch"]["state"],
        "brief_running"
    );
    assert_eq!(launched["terminal"]["cwd"], path);
    assert_eq!(
        fs::read_to_string(root.temp.path().join("worker.brief")).unwrap(),
        "fixture brief\n"
    );

    for args in [
        vec![
            "role",
            "start",
            "other",
            "--main",
            "--client",
            "claude_code",
            "--brief",
            brief,
            "--json",
        ],
        vec!["role", "relaunch", "lead", "--new", "--json"],
        vec!["role", "stop", "lead", "--json"],
        vec!["role", "remove", "lead", "--json"],
        vec!["role", "keep", "worker", "--json"],
        vec!["role", "reap", "worker", "--json"],
        vec!["worktree", "create", "other", "--json"],
        vec!["worktree", "remove", "task", "--json"],
    ] {
        assert_eq!(
            cli_tab(&root, "worker", &args, 3)["code"],
            "permission_denied"
        );
    }

    let wrong_generation = cli_tab(
        &root,
        "lead",
        &["role", "stop", "worker", "--generation", "2", "--json"],
        1,
    );
    assert_eq!(wrong_generation["code"], "generation_mismatch");
    assert_eq!(
        cli_tab(&root, "lead", &["role", "reap", "--json"], 1)["details"]["what"],
        "reap_without_role_ids"
    );

    cli_tab(&root, "lead", &["role", "keep", "worker", "--json"], 0);
    assert_eq!(
        cli_tab(
            &root,
            "lead",
            &["role", "reap", "worker", "--dry-run", "--json"],
            0
        )["kept"][0]["reason"],
        "kept"
    );
    cli_tab(
        &root,
        "lead",
        &["role", "keep", "worker", "--off", "--json"],
        0,
    );
    let relaunched = cli_tab(
        &root,
        "lead",
        &[
            "role",
            "relaunch",
            "worker",
            "--new",
            "--brief",
            brief,
            "--wait-rest",
            "5",
            "--json",
        ],
        0,
    );
    assert_eq!(relaunched["terminal"]["generation"], 2);
    assert_eq!(
        cli_tab(
            &root,
            "lead",
            &["role", "stop", "worker", "--generation", "1", "--json"],
            1
        )["code"],
        "generation_mismatch"
    );
    assert_eq!(
        cli_tab(&root, "lead", &["role", "show", "worker", "--json"], 0)["terminal"]["generation"],
        2
    );
    assert_eq!(
        cli_tab(&root, "lead", &["role", "show", "worker", "--json"], 0)["terminal"]["state"],
        "running"
    );
    cli_tab(
        &root,
        "lead",
        &[
            "terminal",
            "wait",
            "worker",
            "--until",
            "at_rest",
            "--timeout",
            "3",
            "--json",
        ],
        0,
    );

    let idle = cli_tab(
        &root,
        "lead",
        &[
            "role",
            "start",
            "idle",
            "--main",
            "--client",
            "claude_code",
            "--brief",
            brief,
            "--json",
        ],
        0,
    );
    let named = cli_tab(&root, "lead", &["role", "reap", "worker", "--json"], 0);
    assert_eq!(named["reaped"][0]["role_id"], launched["role"]["id"]);
    let repeated = cli_tab(&root, "lead", &["role", "reap", "worker", "--json"], 0);
    assert_eq!(repeated["reaped"], json!([]));
    assert_eq!(repeated["kept"][0]["role_id"], launched["role"]["id"]);
    assert_eq!(repeated["kept"][0]["reason"], "gone");
    assert!(Path::new(path).exists());
    assert_eq!(
        cli_tab(&root, "lead", &["role", "show", "idle", "--json"], 0)["role"]["id"],
        idle["role"]["id"]
    );
    cli_tab(&root, "lead", &["worktree", "remove", "task", "--json"], 0);
    assert!(!Path::new(path).exists());
    cli_tab(&root, "lead", &["role", "remove", "idle", "--json"], 0);
    let removed = cli_tab(&root, "lead", &["role", "reap", "idle", "--json"], 0);
    assert_eq!(removed["kept"][0]["role_id"], idle["role"]["id"]);
    assert_eq!(removed["kept"][0]["reason"], "gone");
    let unknown = cli_tab(&root, "lead", &["role", "reap", "never-ran", "--json"], 1);
    assert_eq!(unknown["code"], "not_found");
}

#[test]
fn worktree_cli_uses_explicit_base_and_reconfirms_changed_ignored_files() {
    if !waiting::in_delegated_scope(
        "writes::worktree_cli_uses_explicit_base_and_reconfirms_changed_ignored_files",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project_id, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project_id, &account, "lead", "lead");

    assert_eq!(
        cli_tab(
            &root,
            "lead",
            &[
                "worktree",
                "create",
                "task",
                "--existing-branch",
                "topic",
                "--base",
                "main",
                "--json"
            ],
            2
        )["code"],
        "usage"
    );
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--detach",
            root.temp.path().join("external").to_str().unwrap(),
        ],
    );
    let external = cli_tab(&root, "lead", &["worktree", "list", "--json"], 0)["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tree| tree["location"] == "external")
        .unwrap()
        .clone();
    let id = external["id"].as_str().unwrap();
    let path = Path::new(external["path"].as_str().unwrap());
    let worker = cli_tab(
        &root,
        "lead",
        &[
            "role",
            "start",
            "worker",
            "--worktree",
            id,
            "--client",
            "claude_code",
            "--brief",
            brief.to_str().unwrap(),
            "--json",
        ],
        0,
    );
    assert_eq!(worker["role"]["worktree_id"], id);
    cli_tab(
        &root,
        "lead",
        &[
            "terminal",
            "wait",
            "worker",
            "--until",
            "at_rest",
            "--timeout",
            "3",
            "--json",
        ],
        0,
    );
    cli_tab(&root, "lead", &["role", "reap", "worker", "--json"], 0);
    git(
        &repo,
        &[
            "config",
            "core.excludesFile",
            root.temp.path().join("ignore").to_str().unwrap(),
        ],
    );
    fs::write(root.temp.path().join("ignore"), "scratch/\n").unwrap();
    fs::create_dir(path.join("scratch")).unwrap();
    fs::write(path.join("scratch/first"), "fixture").unwrap();
    let ignored = cli_tab(
        &root,
        "lead",
        &["worktree", "remove", id, "--external", "--json"],
        1,
    );
    assert_eq!(ignored["code"], "worktree_has_ignored");
    assert_eq!(ignored["details"]["count"], 1);
    let digest = ignored["details"]["digest"].as_str().unwrap();
    assert!(
        ignored["details"]["command"]
            .as_str()
            .unwrap()
            .contains(digest)
    );

    send(
        &root,
        "lead",
        &[
            "worktree",
            "remove",
            id,
            "--external",
            "--accept-ignored",
            digest,
            "--json",
        ],
    );
    let card = pending(&mut owner, &project_id);
    assert_eq!(
        card["reasons"],
        json!(["external_worktree", "ignored_files"])
    );
    fs::write(path.join("scratch/second"), "fixture").unwrap();
    decision(&mut owner, &card["id"], "approve");
    let reply = answer(&root, "lead");
    assert_eq!(reply["status"], 1, "{reply}");
    let changed: Value =
        serde_json::from_str(reply["stderr"].as_str().unwrap().lines().last().unwrap()).unwrap();
    assert_eq!(changed["code"], "worktree_has_ignored");
    assert_eq!(changed["details"]["count"], 2);
    let new_digest = changed["details"]["digest"].as_str().unwrap();
    assert_ne!(digest, new_digest);
    send(
        &root,
        "lead",
        &[
            "worktree",
            "remove",
            id,
            "--external",
            "--accept-ignored",
            new_digest,
            "--json",
        ],
    );
    let next = pending(&mut owner, &project_id);
    assert_ne!(next["id"], card["id"]);
    decision(&mut owner, &next["id"], "approve");
    let reply = answer(&root, "lead");
    assert_eq!(reply["status"], 0, "{reply}");
    assert!(!path.exists());

    let detached = root.temp.path().join("projects/detached");
    fs::create_dir(&detached).unwrap();
    git(&detached, &["init", "-b", "topic"]);
    git(
        &detached,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Fixture",
        ],
    );
    git(&detached, &["checkout", "--detach"]);
    let found = owner.call(
        "project.register",
        json!({"path":detached,"key":"detached"}),
        Some(Uuid::now_v7()),
    );
    assert!(found["project"]["default_branch"].is_null());
    let missing = result(
        &mut root.cli(
            cli(),
            &[
                "worktree",
                "create",
                "task",
                "--project",
                "detached",
                "--json",
            ],
        ),
        2,
    );
    assert!(
        read_json(&missing.stderr)["message"]
            .as_str()
            .unwrap()
            .contains("--base")
    );
    let child = root
        .cli(
            cli(),
            &[
                "worktree",
                "create",
                "task",
                "--project",
                "detached",
                "--base",
                "topic",
                "--json",
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let card = pending(&mut owner, &found["project"]["id"]);
    decision(&mut owner, &card["id"], "approve");
    let done = child.wait_with_output().unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert_eq!(read_json(&done.stdout)["base_ref"], "topic");
}

fn start_command(root: &Root, name: &str, brief: &Path, id: &str) -> Command {
    let mut command = root.cli(
        cli(),
        &[
            "role",
            "start",
            name,
            "--main",
            "--client",
            "claude_code",
            "--brief",
            brief.to_str().unwrap(),
            "--session",
            "control-lead",
            "--op-id",
            id,
            "--json",
        ],
    );
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

fn receipt(root: &Root, id: &str, exit: i32) -> Value {
    let output = result(
        &mut root.cli(
            cli(),
            &["operation", id, "--session", "control-lead", "--json"],
        ),
        exit,
    );
    read_json(if exit == 0 {
        &output.stdout
    } else {
        &output.stderr
    })
}

fn reached(root: &Root, point: &str) {
    poll(|| {
        root.temp
            .path()
            .join(format!("{point}.reached"))
            .exists()
            .then_some(())
    });
}

#[test]
fn killing_cli_before_and_after_admission_preserves_one_generation() {
    if !waiting::in_delegated_scope(
        "writes::killing_cli_before_and_after_admission_preserves_one_generation",
    ) {
        return;
    }
    let root = Root::new();
    let pause = |point| format!("{point}=pause:{}", root.temp.path().display());
    let core = start_core(&root, Some(&pause("start_admitted")));
    let mut owner = core.owner();
    let (_, project_id, _, brief) = prepare(&root, &mut owner);
    complete_open(&root, &mut owner, &project_id);

    let before = Uuid::now_v7().to_string();
    let mut command = start_command(&root, "before", &brief, &before)
        .env("ADE_TEST_CREATE_FAULT", pause("cli_before_write"))
        .spawn()
        .unwrap();
    reached(&root, "cli_before_write");
    command.kill().unwrap();
    let output = command.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains(&before));
    assert_eq!(receipt(&root, &before, 1)["code"], "not_found");

    let retry = start_command(&root, "before", &brief, &before)
        .spawn()
        .unwrap();
    reached(&root, "start_admitted");
    fs::write(root.temp.path().join("start_admitted.go"), "").unwrap();
    let output = retry.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(read_json(&output.stdout)["terminal"]["generation"], 1);
    assert_eq!(
        receipt(&root, &before, 0)["operation"]["state"],
        "succeeded"
    );

    fs::remove_file(root.temp.path().join("start_admitted.reached")).unwrap();
    fs::remove_file(root.temp.path().join("start_admitted.go")).unwrap();
    let after = Uuid::now_v7().to_string();
    let mut command = start_command(&root, "after", &brief, &after)
        .spawn()
        .unwrap();
    reached(&root, "start_admitted");
    command.kill().unwrap();
    command.wait().unwrap();
    fs::write(root.temp.path().join("start_admitted.go"), "").unwrap();
    let stored = poll(|| {
        let reply = receipt(&root, &after, 0);
        (reply["operation"]["state"] == "succeeded").then_some(reply)
    });
    let replay = result(&mut start_command(&root, "after", &brief, &after), 0);
    assert_eq!(
        read_json(&replay.stdout)["terminal"]["id"],
        stored["operation"]["result"]["terminal"]["id"]
    );
    assert_eq!(read_json(&replay.stdout)["terminal"]["generation"], 1);
    let roles = owner.call("role.list", json!({"project_id":project_id}), None);
    assert_eq!(roles["roles"].as_array().unwrap().len(), 2);
}

#[test]
fn dead_core_replays_stored_start_or_reports_unknown_after_thirty_seconds() {
    if !waiting::in_delegated_scope(
        "writes::dead_core_replays_stored_start_or_reports_unknown_after_thirty_seconds",
    ) {
        return;
    }
    for restart in [true, false] {
        let root = Root::new();
        let pause = |point| format!("{point}=pause:{}", root.temp.path().display());
        let mut core = start_core(&root, Some(&pause("start_before_answer")));
        let mut owner = core.owner();
        let (_, project_id, _, brief) = prepare(&root, &mut owner);
        complete_open(&root, &mut owner, &project_id);
        let id = Uuid::now_v7().to_string();
        let mut command = start_command(&root, "silent", &brief, &id);
        if restart {
            command.env(
                "ADE_TEST_CREATE_FAULT",
                pause("cli_session_reconnect_starting"),
            );
        }
        let command = command.spawn().unwrap();
        reached(&root, "start_before_answer");
        let stored = receipt(&root, &id, 0);
        assert_eq!(stored["operation"]["state"], "succeeded");
        let terminal = stored["operation"]["result"]["terminal"]["id"].clone();
        let at = Instant::now();
        core.child.kill().unwrap();
        core.child.wait().unwrap();
        drop(core);

        if restart {
            // A killed test core leaves its loopback port file behind.
            fs::remove_file(root.temp.path().join("port.json")).unwrap();
            let core = start_core(&root, Some(&pause("store_before_open")));
            reached(&root, "store_before_open");
            reached(&root, "cli_session_reconnect_starting");
            for point in ["store_before_open", "cli_session_reconnect_starting"] {
                fs::write(root.temp.path().join(format!("{point}.go")), b"").unwrap();
            }
            let mut owner = core.owner();
            let output = command.wait_with_output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(1),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let replay = read_json(&output.stdout);
            assert_eq!(replay["terminal"]["generation"], 1);
            assert_eq!(replay["terminal"]["id"], terminal);
            assert_eq!(replay["role"]["control"]["launch"]["state"], "exited");
            let roles = owner.call("role.list", json!({"project_id":project_id}), None);
            assert_eq!(roles["roles"].as_array().unwrap().len(), 1);
        } else {
            let output = command.wait_with_output().unwrap();
            assert_eq!(output.status.code(), Some(5));
            assert!(at.elapsed() >= Duration::from_secs(29));
            let stderr = String::from_utf8_lossy(&output.stderr);
            let failure: Value = serde_json::from_str(stderr.lines().last().unwrap()).unwrap();
            assert_eq!(failure["outcome"], "unknown");
            assert_eq!(failure["details"]["op_id"], id);
        }
    }
}

#[test]
fn named_reap_keeps_standing_and_running_codex_until_stopped() {
    if !waiting::in_delegated_scope(
        "writes::named_reap_keeps_standing_and_running_codex_until_stopped",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project_id, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project_id, &account, "lead", "lead");
    let designer = cli_tab(
        &root,
        "lead",
        &[
            "role",
            "start",
            "designer",
            "--main",
            "--client",
            "claude_code",
            "--brief",
            brief.to_str().unwrap(),
            "--json",
        ],
        0,
    );
    let db =
        rusqlite::Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    db.busy_timeout(BOUND).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE roles SET standing = ?1 WHERE id = ?2",
            rusqlite::params![
                r#"{"area":"design","reason":"queue"}"#,
                designer["role"]["id"].as_str().unwrap()
            ]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        cli_tab(&root, "lead", &["role", "reap", "designer", "--json"], 0)["kept"][0]["reason"],
        "standing"
    );

    let home = root.temp.path().join("codex-home");
    fs::create_dir(&home).unwrap();
    let codex = owner.call(
        "account.register",
        json!({"client":"codex","kind":"subscription","path":home}),
        Some(Uuid::now_v7()),
    );
    let codex_id = codex["account"]["id"].as_str().unwrap();
    owner.call(
        "control.overage.set",
        json!({"project_id":project_id,"account_id":codex_id,"allowed":true}),
        None,
    );
    send(
        &root,
        "lead",
        &[
            "role",
            "start",
            "coder",
            "--main",
            "--client",
            "codex",
            "--account",
            codex_id,
            "--brief",
            brief.to_str().unwrap(),
            "--json",
        ],
    );
    let reply = answer(&root, "lead");
    assert_eq!(reply["status"], 5, "{reply}");
    let launch: Value = serde_json::from_str(reply["stdout"].as_str().unwrap()).unwrap();
    assert_eq!(launch["outcome"], "unverified");
    assert_eq!(launch["role"]["control"]["launch"]["reason"], "no_source");
    assert_eq!(
        cli_tab(&root, "lead", &["role", "reap", "coder", "--json"], 0)["kept"][0]["reason"],
        "no_source"
    );
    cli_tab(&root, "lead", &["role", "stop", "coder", "--json"], 0);
    let reaped = cli_tab(&root, "lead", &["role", "reap", "coder", "--json"], 0);
    assert_eq!(reaped["reaped"][0]["outcome"], "already_exited");
}
