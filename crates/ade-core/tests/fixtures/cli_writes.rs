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
        ade_platform::fixture_fs::write_script(
            &client,
            &format!(
                "#!/bin/sh\n{}export ADE_CT5_VENDOR={vendor}\nexec {:?} {:?} \"$@\"\n",
                claude_answers::script(),
                node.trim(),
                script
            ),
            0o700,
        )
        .unwrap();
    }
    let profile = "export PATH=\"$HOME/bin:$PATH\"\n";
    for name in [".bash_profile", ".bashrc", ".profile"] {
        fs::write(home.join(name), profile).unwrap();
    }

    let mut command = root.core_command(cli());
    command
        .env("HOME", &home)
        .env("ADE_PLATFORM_TRACE", root.temp.path().join("trace.jsonl"))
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

/// The PM's first task names the same command for a missing lead and the lead
/// the wizard left waiting. Run it in the PM's own tab, through the real CLI.
#[test]
fn a_pm_starts_a_missing_or_waiting_lead_with_lead_rights() {
    if !waiting::in_delegated_scope(
        "writes::a_pm_starts_a_missing_or_waiting_lead_with_lead_rights",
    ) {
        return;
    }
    for waiting in [false, true] {
        let root = Root::new();
        let core = start_core(&root, None);
        let mut owner = core.owner();
        let account = owner.call(
            "account.create",
            json!({"client":"claude_code","label":"Main","kind":"subscription"}),
            Some(Uuid::now_v7()),
        )["account"]["id"]
            .clone();
        owner.call("account.check_sign_in", json!({"account_id":account}), None);
        owner.call(
            "account.update",
            json!({"account_id":account,"overage":"none"}),
            None,
        );
        let mut roles = vec![json!({
            "key":"pm","title":"PM","client":"claude_code","account_id":account,"start":"now"
        })];
        if waiting {
            roles.push(json!({
                "key":"lead","title":"Development","client":"claude_code",
                "account_id":account,"start":"later"
            }));
        }
        let args = json!({
            "name":"Team","key":"team","code":{"kind":"new"},"agent_mode":"team","roles":roles
        });
        let runtime = runtime();
        let stream = runtime
            .block_on(root.platform.ipc.connect(BOUND))
            .unwrap()
            .stream;
        let mut wizard = Owner {
            stream,
            runtime,
            id: 0,
        };
        wizard.send(&json!({
            "t":"hello","protocol":{"versions":[1]},
            "client":{"name":"ade-test","version":"1"},
            "features":["agents","accounts","create_project"],"auth":{"scheme":"peer"}
        }));
        assert_eq!(wizard.receive()["t"], "welcome");
        let plan = wizard.call("project.plan", json!({"args":args}), None);
        assert_eq!(plan["plan"]["problems"], json!([]), "{plan}");
        let created = wizard.call(
            "project.create",
            json!({"args":args,"plan_hash":plan["plan_hash"]}),
            Some(Uuid::now_v7()),
        );
        assert_eq!(created["creation"]["state"], "done", "{created}");
        let project = &created["project"]["id"];
        let listed = owner.call("role.list", json!({"project_id":project}), None);
        let roles = listed["roles"].as_array().unwrap();
        let pm = roles.iter().find(|role| role["key"] == "pm").unwrap();
        assert_eq!(pm["control"]["set"], "pm", "{pm}");
        let before = roles.iter().find(|role| role["key"] == "lead");
        assert_eq!(before.is_some(), waiting, "{listed}");
        if let Some(lead) = before {
            assert_eq!(lead["state"], "never_started", "{lead}");
            assert_eq!(lead["control"]["set"], "lead", "{lead}");
        }
        let brief = root.temp.path().join("brief.txt");
        fs::write(&brief, "Lead the team.\n").unwrap();
        // The fixture answers by the role's key.
        let key = pm["key"].as_str().unwrap();
        send(
            &root,
            key,
            &[
                "role",
                "start",
                "lead",
                "--as",
                "lead",
                "--main",
                "--brief",
                brief.to_str().unwrap(),
                "--client",
                "claude_code",
                "--json",
            ],
        );
        // A new standing role needs the owner's approval. A waiting lead already
        // has its set, so the CLI answers directly in that case (control.md 5.1).
        let reply_file = root.temp.path().join(format!("{key}.answer"));
        let approval = poll(|| {
            if reply_file.exists() {
                return Some(None);
            }
            owner.call("control.approval.list", json!({"project_id":project}), None)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|card| card["state"] == "pending")
                .cloned()
                .map(Some)
        });
        if let Some(card) = &approval {
            assert!(!waiting, "{card}");
            assert_eq!(card["reasons"], json!(["standing_role"]), "{card}");
            assert_eq!(card["subject"]["terms"]["set"], "lead", "{card}");
            decision(&mut owner, &card["id"], "approve");
        }
        let reply = answer(&root, key);
        assert_eq!(reply["status"], 0, "{reply}");
        if approval.is_some() {
            assert!(
                reply["stderr"].as_str().unwrap().lines().any(|line| line
                    == "ade: waiting for the owner to approve agent.start. If this command ends first, tell the owner that the request waits in adehq, and after the approval run exactly the same command again; a changed text or brief is a new request."),
                "{reply}"
            );
        }
        let started: Value =
            serde_json::from_str(reply["stdout"].as_str().unwrap().lines().last().unwrap())
                .unwrap();
        let lead = &started["role"];
        assert_eq!(lead["key"], "lead", "{started}");
        assert_eq!(
            lead["control"]["set"], "lead",
            "PM start must return lead rights: {started}"
        );
        assert_eq!(approval.is_some(), !waiting, "{started}");
        assert_eq!(
            lead["control"]["launch"]["state"], "brief_running",
            "{started}"
        );
        if let Some(waiting) = before {
            assert_eq!(lead["id"], waiting["id"], "{started}");
        }
    }
}

#[test]
fn journal_reap_keeps_protected_roles_and_task_close_survives_a_failed_stop() {
    use rusqlite::{Connection, params};
    use std::collections::BTreeMap;

    if !waiting::in_delegated_scope(
        "writes::journal_reap_keeps_protected_roles_and_task_close_survives_a_failed_stop",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "planner", "pm");
    let db = Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    db.busy_timeout(BOUND).unwrap();
    let start = |key, seat| {
        cli_tab(
            &root,
            "planner",
            &[
                "role",
                "start",
                key,
                "--as",
                seat,
                "--main",
                "--client",
                "claude_code",
                "--brief",
                brief.to_str().unwrap(),
                "--json",
            ],
            0,
        )
    };
    let role_id = |role: Value| role["role"]["id"].as_str().unwrap().to_owned();
    let wait_at_rest = |key| {
        cli_tab(
            &root,
            "planner",
            &[
                "terminal",
                "wait",
                key,
                "--until",
                "at_rest",
                "--timeout",
                "5",
                "--json",
            ],
            0,
        );
    };
    // The journal fixtures include roles with no tab, whose protection does not depend on rest.
    let seed = |key: &str, seat: &str, starter: &str| {
        let id = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at, seat, started_by)
             VALUES (?1, ?2, ?3, ?3, 'claude_code', 'never_started', 1, 1, ?4, ?5)",
            params![id, project.as_str().unwrap(), key, seat, json!({"kind":starter}).to_string()],
        ).unwrap();
        id
    };
    let mut task = |title: &str| {
        owner.call(
            "task.create",
            json!({"project_id":project,"kind":"research","title":title}),
            Some(Uuid::now_v7()),
        )["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let closing = task("Main task");
    let in_review = task("Author's task in review");
    let other_open = task("Other task");
    let manual_close = task("Available to manual reap");
    let current = |role: &str| -> bool {
        db.query_row(
            "SELECT removed_at IS NULL FROM roles WHERE id = ?1",
            [role],
            |row| row.get(0),
        )
        .unwrap()
    };
    let worked_on = |task: &str, role: &str, purpose: &str, open: bool| {
        let written = db.execute(
            "INSERT INTO task_assignments (id, task_id, parent_id, role_id, purpose, attempt, by_actor, started_at, ended_at, end)
             SELECT ?1, task_id, id, ?3, ?4, 1, '{\"kind\":\"owner\"}', started_at,
                    CASE WHEN NOT ?5 THEN started_at END,
                    CASE WHEN NOT ?5 THEN json_object('reason', 'returned', 'at',
                         strftime('%Y-%m-%dT%H:%M:%fZ', started_at / 1000.0, 'unixepoch')) END
             FROM task_assignments WHERE task_id = ?2 AND parent_id IS NULL AND ended_at IS NULL",
            params![Uuid::now_v7().to_string(), task, role, purpose, open],
        ).unwrap();
        assert_eq!(written, 1);
    };

    let ended = role_id(start("ended", "worker"));
    cli_tab(&root, "planner", &["role", "stop", "ended", "--json"], 0);
    let reviewer = role_id(start("reviewer", "reviewer"));
    wait_at_rest("reviewer");
    let author = role_id(start("author", "worker"));
    wait_at_rest("author");
    let waiter = role_id(start("waiter", "worker"));
    wait_at_rest("waiter");
    let working = role_id(start_owner(
        &mut owner, &project, &account, "working", "worker",
    ));
    db.execute(
        "UPDATE roles SET started_by = '{\"kind\":\"cli\"}' WHERE id = ?1",
        [&working],
    )
    .unwrap();
    let failed = start("failed", "worker");
    wait_at_rest("failed");
    let failed_terminal = failed["terminal"]["id"].as_str().unwrap().to_owned();
    let failed = role_id(failed);
    let designer = seed("designer", "worker", "cli");
    db.execute(
        "UPDATE roles SET standing = '{\"area\":\"design\",\"reason\":\"queue\"}' WHERE id = ?1",
        [&designer],
    )
    .unwrap();
    let owner_worker = seed("owner-worker", "worker", "owner");
    let busy_worker = seed("busy-worker", "worker", "cli");
    let kept = seed("kept", "worker", "cli");
    let manual = seed("manual", "worker", "cli");
    let lead = seed("lead", "lead", "owner");
    let no_task = seed("no-task", "worker", "cli");
    for role in [&kept, &manual, &waiter] {
        owner.call("role.keep", json!({"role_id":role,"keep":true}), None);
    }
    worked_on(&in_review, &author, "work", false);
    let review_holder = seed("review-holder", "reviewer", "cli");
    worked_on(&in_review, &review_holder, "review", true);
    worked_on(&other_open, &busy_worker, "work", true);
    worked_on(&manual_close, &manual, "work", false);
    worked_on(&manual_close, &waiter, "work", false);
    let trace = root.temp.path().join("trace.jsonl");
    let kept_trace = |task_key: &str| -> Option<BTreeMap<String, String>> {
        let lines = fs::read_to_string(&trace).ok()?;
        Some(
            lines
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|event| event["stage"] == "role.reap.kept" && event["task"] == task_key)
                .map(|event| {
                    (
                        event["role"].as_str().unwrap_or_default().into(),
                        event["reason"].as_str().unwrap().into(),
                    )
                })
                .collect(),
        )
    };
    let closed = owner.call(
        "task.close",
        json!({"task_id":manual_close,"outcome":"abandoned"}),
        Some(Uuid::now_v7()),
    );
    let task_key = closed["task"]["key"].as_str().unwrap();
    assert_eq!(
        poll(|| {
            let kept = kept_trace(task_key)?;
            (kept.len() >= 2).then_some(kept)
        }),
        BTreeMap::from([
            ("manual".into(), "kept".into()),
            ("waiter".into(), "kept".into())
        ])
    );
    owner.call("role.keep", json!({"role_id":waiter,"keep":false}), None);
    send(
        &root,
        "waiter",
        &[
            "terminal",
            "wait",
            "planner",
            "--until",
            "ended",
            "--timeout",
            "45",
            "--json",
        ],
    );

    let reap = |dry_run| {
        let mut args = vec!["role", "reap", "--json"];
        if dry_run {
            args.push("--dry-run");
        }
        cli_tab(&root, "planner", &args, 0)
    };
    poll(|| {
        reap(true)["kept"]
            .as_array()
            .unwrap()
            .iter()
            .any(|role| role["role_id"] == waiter && role["reason"] == "waiting")
            .then_some(())
    });

    worked_on(&closing, &reviewer, "review", false);
    for role in [
        &ended,
        &author,
        &designer,
        &owner_worker,
        &busy_worker,
        &kept,
        &working,
        &failed,
        &waiter,
        &lead,
    ] {
        worked_on(&closing, role, "work", false);
    }
    let before = reap(true);
    assert_eq!(
        before["kept"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["role_id"] == author)
            .unwrap()["reason"],
        "task_open"
    );
    db.execute_batch(&format!(
        "CREATE TRIGGER fixture_stop_failure BEFORE UPDATE ON generations
         WHEN NEW.terminal_id = '{failed_terminal}' AND NEW.end_reason = 'closed'
         BEGIN SELECT RAISE(ABORT, 'fixture stop failure'); END;"
    ))
    .unwrap();
    let closed = owner.call(
        "task.close",
        json!({"task_id":closing,"outcome":"abandoned"}),
        Some(Uuid::now_v7()),
    );
    assert_eq!(closed["task"]["status"], "closed");
    let protected = [
        (&author, "author", "task_open"),
        (&designer, "designer", "standing"),
        (&owner_worker, "owner-worker", "owner_started"),
        (&busy_worker, "busy-worker", "task_open"),
        (&kept, "kept", "kept"),
        (&working, "working", "working"),
        (&waiter, "waiter", "waiting"),
    ];
    let mut expected_trace: BTreeMap<_, _> = protected
        .into_iter()
        .map(|(_, key, reason)| (key.to_owned(), reason.to_owned()))
        .collect();
    expected_trace.insert("failed".into(), "failed".into());
    expected_trace.insert("lead".into(), "standing".into());
    let task_key = closed["task"]["key"].as_str().unwrap();
    let recorded = poll(|| {
        let roles = kept_trace(task_key)?;
        (roles.contains_key("failed") && roles.len() >= expected_trace.len()).then_some(roles)
    });
    assert_eq!(recorded, expected_trace);
    db.execute_batch("DROP TRIGGER fixture_stop_failure")
        .unwrap();
    assert!(!current(&ended));
    assert!(!current(&reviewer));
    assert!(current(&lead));
    assert!(current(&failed));

    owner.call("role.keep", json!({"role_id":failed,"keep":true}), None);
    owner.call("role.keep", json!({"role_id":manual,"keep":false}), None);
    for index in 0..25 {
        seed(&format!("extra-{index}"), "worker", "cli");
    }
    db.execute(
        "UPDATE roles SET created_at = (SELECT max(created_at) + 1 FROM roles) WHERE id = ?1",
        [&manual],
    )
    .unwrap();
    let preview = reap(true);
    assert_eq!(preview["reaped"][0]["role_id"], manual);
    assert_eq!(preview["kept"].as_array().unwrap().len(), 19);
    assert_eq!(preview["more"], true);
    assert!(current(&manual));
    let result = reap(false);
    assert_eq!(result, preview);
    assert!(!current(&manual));
    assert!(current(&lead));
    let reasons = result["kept"]
        .as_array()
        .unwrap()
        .iter()
        .map(|role| {
            (
                role["role_id"].as_str().unwrap(),
                role["reason"].as_str().unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    for (role, _, reason) in protected
        .into_iter()
        .chain([(&no_task, "no-task", "no_task")])
    {
        assert_eq!(reasons[role.as_str()], reason);
        assert!(current(role));
    }
    assert!(!reasons.contains_key(lead.as_str()));
    let limited = reap(true);
    assert_eq!(limited["reaped"], json!([]));
    assert_eq!(limited["kept"].as_array().unwrap().len(), 20);
    assert_eq!(limited["more"], true);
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
        format!("fixture brief\n{}", super::task_commands::OPEN_WAIT)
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
    let unnamed = cli_tab(&root, "lead", &["role", "reap", "--json"], 0);
    assert_eq!(unnamed["reaped"], json!([]));
    assert_eq!(unnamed["kept"][0]["role_id"], launched["role"]["id"]);
    assert_eq!(unnamed["kept"][0]["reason"], "no_task");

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
fn worktree_remove_asks_the_remote_main_and_a_refusal_says_what_to_do() {
    if !waiting::in_delegated_scope(
        "writes::worktree_remove_asks_the_remote_main_and_a_refusal_says_what_to_do",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project, account, _) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "lead", "lead");
    let commit = |dir: &Path| {
        let author = ["user.email=test@example.invalid", "user.name=Fixture"];
        git(
            dir,
            &[
                "-c",
                author[0],
                "-c",
                author[1],
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "Fixture",
            ],
        );
    };
    let tip = |name: &str| {
        let mut command = Command::new("git");
        let output = result(command.arg("-C").arg(&repo).args(["rev-parse", name]), 0);
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    // Fetched, and nobody updated the local main branch.
    let local = tip("main");
    commit(&repo);
    let url = "https://example.invalid/alpha.git";
    git(&repo, &["remote", "add", "origin", url]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&repo, &["reset", "--hard", "HEAD~1"]);
    let remote = tip("origin/main");
    assert_ne!(local, remote);

    let create = |task: &str| {
        let made = cli_tab(
            &root,
            "lead",
            &[
                "worktree",
                "create",
                task,
                "--base",
                "origin/main",
                "--json",
            ],
            0,
        );
        assert_eq!(made["worktree"]["base_commit"], remote);
        PathBuf::from(made["worktree"]["path"].as_str().unwrap())
    };
    let path = create("read-only");
    let removed = cli_tab(
        &root,
        "lead",
        &[
            "worktree",
            "remove",
            "read-only",
            "--delete-branch",
            "--json",
        ],
        0,
    );
    assert_eq!(
        removed["evidence"],
        json!({"kind":"merged","ref":"refs/remotes/origin/main","commit":remote})
    );
    assert_eq!(removed["branch"]["outcome"], "deleted");
    assert!(!path.exists());

    let path = create("own-work");
    commit(&path);
    let refused = |args: &[&str], parts: &[&str]| {
        send(&root, "lead", args);
        let reply = answer(&root, "lead");
        assert_eq!(reply["status"], 1, "{reply}");
        let told = reply["stderr"].as_str().unwrap();
        for part in parts {
            assert!(told.contains(part), "{part}: {told}");
        }
        assert!(path.is_dir());
    };
    let plain = ["worktree", "remove", "own-work"];
    let with_branch = ["worktree", "remove", "own-work", "--delete-branch"];
    let local = format!("refs/heads/main at {local}");
    let remote = format!("refs/remotes/origin/main at {remote}");
    for args in [&plain[..], &with_branch] {
        refused(
            args,
            &[
                "ade: branch_not_merged_or_pushed:",
                &local,
                &remote,
                "git fetch --all",
                "git push -u",
                "can go without --delete-branch",
            ],
        );
    }

    // Pushed, as the advice says: the folder may go now, and its branch may not.
    let own = tip("own-work");
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/own-work", "own-work"],
    );
    git(
        &repo,
        &["branch", "--set-upstream-to=origin/own-work", "own-work"],
    );
    refused(
        &with_branch,
        &[
            "ade: branch_not_merged:",
            "git fetch --all",
            "leave out --delete-branch",
        ],
    );
    let removed = cli_tab(
        &root,
        "lead",
        &["worktree", "remove", "own-work", "--json"],
        0,
    );
    assert_eq!(removed["evidence"]["kind"], "pushed");
    assert!(!path.exists());
    assert_eq!(tip("own-work"), own);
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
    // With a brief the command waits 30 s for a Codex launch to confirm it (control.md 6.4), and
    // this Codex never does. The usual bound comes on top of the product's own.
    let confirmed_by = Instant::now() + Duration::from_secs(30) + BOUND;
    let answered = root.temp.path().join("lead.answer");
    let reply = loop {
        if let Ok(bytes) = fs::read(&answered) {
            fs::remove_file(&answered).unwrap();
            break serde_json::from_slice::<Value>(&bytes).unwrap();
        }
        assert!(
            Instant::now() < confirmed_by,
            "the start did not answer within its 30 s and the usual bound"
        );
        thread::sleep(Duration::from_millis(20));
    };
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

#[test]
fn role_tab_can_read_and_change_registered_settings() {
    if !waiting::in_delegated_scope("writes::role_tab_can_read_and_change_registered_settings") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, _) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "worker", "worker");
    let run = |words: &[&str], expected| {
        let mut args = vec!["settings", "--json"];
        args.extend_from_slice(words);
        cli_tab(&root, "worker", &args, expected)
    };
    let result = run(&["list"], 0);
    assert!(
        result["settings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|setting| setting["id"] == "terminal_screen_reader")
    );
    let explained = run(&["explain", "terminal_screen_reader"], 0);
    for language in ["ru", "en"] {
        assert!(
            !explained["description"][language]
                .as_str()
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(run(&["get", "terminal_screen_reader"], 0)["value"], false);
    assert_eq!(
        run(&["set", "terminal_screen_reader", "true"], 0)["value"],
        true
    );
    assert_eq!(
        owner.call("settings.get", json!({"id":"terminal_screen_reader"}), None)["value"],
        true
    );
    assert_eq!(run(&["reset", "terminal_screen_reader"], 0)["value"], false);
    // ADE-204: the theme is an app setting the core keeps (core-ipc 20).
    let theme = owner.call("settings.get", json!({"id":"theme"}), None);
    assert_eq!(theme["value"], "system");
    assert_eq!(theme["configured"], false);
    assert_eq!(run(&["set", "theme", "light"], 0)["value"], "light");
    let theme = owner.call("settings.get", json!({"id":"theme"}), None);
    assert_eq!(theme["value"], "light");
    assert_eq!(theme["configured"], true);
    let invalid = run(&["set", "theme", "auto"], 1);
    assert_eq!(invalid["code"], "invalid_argument");
    assert_eq!(run(&["reset", "theme"], 0)["value"], "system");
    assert_eq!(run(&["set", "show_deploy", "false"], 0)["value"], false);
    assert_eq!(
        owner.call(
            "settings.get",
            json!({"id":"show_deploy","project_id":project}),
            None
        )["value"],
        false
    );
    let invalid = run(&["set", "terminal_screen_reader", "yes"], 1);
    assert_eq!(invalid["code"], "invalid_argument");
    assert_eq!(invalid["details"]["expected"], "true or false");
    for id in ["lan_enabled", "lan_port", "phone_access", "cli_sessions"] {
        let blocked = run(&["reset", id], 3);
        assert_eq!(blocked["details"]["reason"], "ui_confirmation_required");
    }
    let policy = run(&["explain", "task_policy"], 0);
    assert_eq!(policy["guard"], "owner_only");
    assert_eq!(policy["managed_in"], "Project Settings > Merge");
    for (change, location) in [
        (
            &["set", "task_policy", "true"][..],
            "Project Settings > Merge",
        ),
        (&["reset", "task_policy"][..], "Project Settings > Merge"),
        (
            &["set", "agent_mode", "single"][..],
            "Project Settings > Project mode",
        ),
        (
            &["reset", "agent_mode"][..],
            "Project Settings > Project mode",
        ),
    ] {
        let blocked = run(change, 3);
        assert_eq!(blocked["code"], "permission_denied");
        assert_eq!(blocked["details"]["reason"], "owner_only");
        let message = blocked["message"].as_str().unwrap();
        assert!(message.contains(location), "{change:?}: {message}");
        assert_eq!(blocked["details"]["id"], change[1]);
        assert_eq!(blocked["details"]["managed_in"], location);
    }
    assert_eq!(run(&["get", "agent_mode"], 0)["value"], "team");
}
