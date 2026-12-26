use super::{
    approvals::{complete_open, project},
    *,
};

fn delegated(test: &str) -> bool {
    waiting::in_delegated_scope(&format!("worktree_create::{test}"))
}

fn start<'a>(root: &'a Root, fault: Option<&str>) -> (Core<'a>, PathBuf) {
    let mut command = root.core_command(Path::new(CORE));
    if let Some(fault) = fault {
        command.env("ADE_TEST_CREATE_FAULT", fault);
    }
    let core = Core {
        root,
        child: command.spawn().unwrap(),
    };
    let mut owner = core.owner();
    let (_, project) = project(root, &mut owner, "alpha");
    owner.call(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
        None,
    );
    complete_open(root, &mut owner, &project);
    (core, root.temp.path().join("projects/.worktrees/alpha"))
}

fn cli(root: &Root, key: &str, options: &[&str]) -> Command {
    let mut command = root.cli(
        Path::new(CORE),
        &[
            "worktree",
            "create",
            key,
            "--session",
            "control-lead",
            "--base",
            "main",
        ],
    );
    command.args(options);
    command
}

#[test]
fn uppercase_task_key_names_the_actual_folder_and_branch() {
    if !delegated("uppercase_task_key_names_the_actual_folder_and_branch") {
        return;
    }
    let root = Root::new();
    let (_core, parent) = start(&root, None);
    let output = result(&mut cli(&root, "DEMO-2", &["--json"]), 0);
    let reply = read_json(&output.stdout);
    assert_eq!(reply["worktree"]["task"], "demo-2");
    assert_eq!(reply["worktree"]["branch"], "demo-2");
    assert_eq!(
        fs::canonicalize(reply["worktree"]["path"].as_str().unwrap()).unwrap(),
        fs::canonicalize(parent.join("demo-2")).unwrap()
    );
    assert!(parent.join("demo-2/.git").is_file());
}

#[test]
fn occupied_name_is_reported_and_two_creates_get_distinct_folders() {
    if !delegated("occupied_name_is_reported_and_two_creates_get_distinct_folders") {
        return;
    }
    let root = Root::new();
    let (_core, parent) = start(&root, None);
    let original = parent.join("demo-2");
    fs::create_dir_all(&original).unwrap();
    fs::write(original.join("keep.txt"), "old folder").unwrap();
    let spawn = || {
        cli(&root, "demo-2", &[])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let children = [spawn(), spawn()];
    let outputs = children.map(|child| child.wait_with_output().unwrap());
    let text = outputs.map(|output| {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("demo-2 was taken"), "{text}");
        text
    });
    for name in ["demo-2-2", "demo-2-3"] {
        let path = parent.join(name);
        let expected = fs::canonicalize(&path).unwrap();
        assert_eq!(
            text.iter()
                .filter(|text| {
                    text.lines()
                        .filter_map(|line| line.split_once('\t'))
                        .any(|(_, path)| fs::canonicalize(path).is_ok_and(|path| path == expected))
                        && text.contains(&format!("Folder {name}"))
                })
                .count(),
            1
        );
        assert!(path.join(".git").is_file());
        git(
            &path,
            &["show-ref", "--verify", &format!("refs/heads/{name}")],
        );
    }
    assert_eq!(
        fs::read_to_string(original.join("keep.txt")).unwrap(),
        "old folder"
    );
}

#[test]
fn suffix_fits_a_maximum_length_key_and_keeps_an_explicit_branch() {
    if !delegated("suffix_fits_a_maximum_length_key_and_keeps_an_explicit_branch") {
        return;
    }
    let root = Root::new();
    let (_core, parent) = start(&root, None);
    let stem = "a".repeat(61);
    let key = format!("{stem}-xy");
    fs::create_dir_all(parent.join(&key)).unwrap();
    let output = result(
        &mut cli(&root, &key, &["--branch", "Explicit", "--json"]),
        0,
    );
    let reply = read_json(&output.stdout);
    assert_eq!(reply["worktree"]["task"], format!("{stem}-2"));
    assert_eq!(reply["worktree"]["branch"], "Explicit");
    assert!(parent.join(format!("{stem}-2/.git")).is_file());
}

#[test]
fn refused_name_explains_the_rule_and_reserved_device() {
    if !delegated("refused_name_explains_the_rule_and_reserved_device") {
        return;
    }
    let root = Root::new();
    let (_core, _) = start(&root, None);
    for (key, message) in [
        (
            "demo_2",
            "A folder name has 1 to 64 letters A-Z, digits or hyphens, and no hyphen at either end. Example: DEMO-2.",
        ),
        ("CON", "CON is a reserved Windows device name."),
    ] {
        let output = cli(&root, key, &[]).output().unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(message), "{stderr}");
    }
}

#[test]
fn explicit_operation_id_replays_its_receipt_and_does_not_number_a_collision() {
    if !delegated("explicit_operation_id_replays_its_receipt_and_does_not_number_a_collision") {
        return;
    }
    let root = Root::new();
    let (_core, parent) = start(&root, None);
    let id = Uuid::now_v7().to_string();
    let mut create = cli(&root, "DEMO-2", &["--op-id", &id, "--json"]);
    let first = read_json(&result(&mut create, 0).stdout);
    let replay = read_json(&result(&mut create, 0).stdout);
    assert_eq!(first["worktree"]["id"], replay["worktree"]["id"]);
    let receipt = result(
        &mut root.cli(
            Path::new(CORE),
            &["operation", &id, "--session", "control-lead", "--json"],
        ),
        0,
    );
    let operation = &read_json(&receipt.stdout)["operation"];
    assert_eq!(operation["state"], "succeeded");
    assert_eq!(
        operation["result"]["worktree"]["id"],
        first["worktree"]["id"]
    );

    let other = Uuid::now_v7().to_string();
    let refusal = result(&mut cli(&root, "DEMO-2", &["--op-id", &other]), 1);
    let stderr = String::from_utf8(refusal.stderr).unwrap();
    assert!(stderr.contains("demo-2 was taken"), "{stderr}");
    assert!(
        stderr.contains("Choose another task key or folder name"),
        "{stderr}"
    );
    assert!(!parent.join("demo-2-2").exists());
}

#[test]
fn a_lost_answer_after_a_collision_does_not_try_another_number() {
    if !delegated("a_lost_answer_after_a_collision_does_not_try_another_number") {
        return;
    }
    let root = Root::new();
    let point = "worktree_create_before_answer";
    let fault = format!("{point}=pause:{}", root.temp.path().display());
    let (mut core, parent) = start(&root, Some(&fault));
    fs::create_dir_all(parent.join("demo-2")).unwrap();
    let child = cli(&root, "demo-2", &["--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    poll(|| {
        root.temp
            .path()
            .join(format!("{point}.reached"))
            .exists()
            .then_some(())
    });
    assert!(parent.join("demo-2-2/.git").is_file());
    core.child.kill().unwrap();
    core.child.wait().unwrap();

    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(5), "{stderr}");
    let error = cli_error(&output);
    let writes: Vec<_> = stderr
        .lines()
        .filter_map(|line| line.strip_prefix("op_id: "))
        .collect();
    assert_eq!(writes.len(), 2, "{stderr}");
    assert_ne!(writes[0], writes[1]);
    assert_eq!(error["outcome"], "unknown");
    assert_eq!(error["details"]["op_id"], writes[1]);
    assert!(!parent.join("demo-2-3").exists());
}

#[test]
fn a_kept_numbered_branch_advances_to_the_next_folder_and_branch() {
    if !delegated("a_kept_numbered_branch_advances_to_the_next_folder_and_branch") {
        return;
    }
    let root = Root::new();
    let (_core, parent) = start(&root, None);
    result(&mut cli(&root, "demo-2", &[]), 0);
    let second = result(&mut cli(&root, "demo-2", &["--json"]), 0);
    assert_eq!(read_json(&second.stdout)["worktree"]["task"], "demo-2-2");
    result(
        &mut root.cli(
            Path::new(CORE),
            &[
                "worktree",
                "remove",
                "demo-2-2",
                "--session",
                "control-lead",
            ],
        ),
        0,
    );
    assert!(!parent.join("demo-2-2").exists());
    let repo = root.temp.path().join("projects/alpha");
    git(&repo, &["show-ref", "--verify", "refs/heads/demo-2-2"]);

    let next = result(&mut cli(&root, "demo-2", &["--json"]), 0);
    let worktree = &read_json(&next.stdout)["worktree"];
    assert_eq!(worktree["task"], "demo-2-3");
    assert_eq!(worktree["branch"], "demo-2-3");
    assert!(parent.join("demo-2-3/.git").is_file());
    assert!(!parent.join("demo-2-2").exists());
    git(&repo, &["show-ref", "--verify", "refs/heads/demo-2-2"]);
}

fn continue_a_kept_branch(key: &str, branch: &str, options: &[&str]) {
    let root = Root::new();
    let (_core, parent) = start(&root, None);
    let repo = root.temp.path().join("projects/alpha");
    git(&repo, &["branch", branch]);
    let refused = result(&mut cli(&root, key, options), 1);
    let stderr = String::from_utf8(refused.stderr).unwrap();
    let message = stderr
        .lines()
        .find_map(|line| line.strip_prefix("ade: branch_exists: "))
        .unwrap_or_else(|| panic!("{stderr}"));
    assert_eq!(
        message,
        format!(
            "Branch {branch} already exists. Use --existing-branch {branch} to continue that work, or --branch NAME for a new branch."
        )
    );
    assert!(!parent.join(key).exists());
    assert!(!parent.join(format!("{key}-2")).exists());
    let advice = message.split_once(". Use ").unwrap().1;
    let resume: Vec<_> = advice
        .split_once(" to continue")
        .unwrap()
        .0
        .split_whitespace()
        .collect();
    let mut command = root.cli(Path::new(CORE), &["worktree", "create", key]);
    command
        .args(resume)
        .args(["--session", "control-lead", "--json"]);
    let created = result(&mut command, 0);
    let worktree = &read_json(&created.stdout)["worktree"];
    assert_eq!(worktree["task"], key);
    assert_eq!(worktree["branch"], branch);
    assert!(parent.join(key).join(".git").is_file());
}

#[test]
fn a_free_folder_with_a_kept_branch_explains_how_to_resume() {
    if !delegated("a_free_folder_with_a_kept_branch_explains_how_to_resume") {
        return;
    }
    continue_a_kept_branch("demo-2", "demo-2", &[]);
}

#[test]
fn a_free_folder_with_an_explicit_branch_explains_how_to_resume() {
    if !delegated("a_free_folder_with_an_explicit_branch_explains_how_to_resume") {
        return;
    }
    let op = Uuid::now_v7().to_string();
    continue_a_kept_branch("demo-2", "kept", &["--branch", "kept", "--op-id", &op]);
}

fn folder_taken_while_approval_waits(decision: &str) -> String {
    let root = Root::new();
    let (core, parent) = start(&root, None);
    let mut owner = core.owner();
    let listed = owner.call("project.list", json!({}), None);
    let project = listed["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["key"] == "alpha")
        .unwrap()["id"]
        .clone();
    let mut child = root
        .cli(
            Path::new(CORE),
            &[
                "worktree",
                "create",
                "demo-2",
                "--project",
                "alpha",
                "--base",
                "main",
                "--timeout",
                "30",
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let card = approvals::pending(&mut owner, &project);
    assert_eq!(card["op"], "worktree.create");
    fs::create_dir_all(parent.join("demo-2")).unwrap();
    approvals::decision(&mut owner, &card["id"], decision);

    let cards = poll(|| {
        let reply = owner.call("control.approval.list", json!({"project_id":project}), None);
        let cards = reply["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|approval| approval["op"] == "worktree.create")
            .count();
        (cards > 1 || child.try_wait().unwrap().is_some()).then_some(cards)
    });
    if cards > 1 {
        child.kill().unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(cards, 1, "approval card count: {stderr}");
    assert!(!parent.join("demo-2/.git").exists());
    assert!(!parent.join("demo-2-2").exists());
    let exit = if decision == "approve" { 1 } else { 6 };
    assert_eq!(output.status.code(), Some(exit), "{stderr}");
    stderr
}

#[test]
fn a_folder_taken_during_approval_does_not_request_another_card() {
    if !delegated("a_folder_taken_during_approval_does_not_request_another_card") {
        return;
    }
    let stderr = folder_taken_while_approval_waits("approve");
    assert!(
        stderr
            .contains("Folder demo-2 was taken while the approval waited. Run the command again."),
        "{stderr}"
    );
}

#[test]
fn a_denied_request_stays_denied_if_the_folder_is_taken() {
    if !delegated("a_denied_request_stays_denied_if_the_folder_is_taken") {
        return;
    }
    let stderr = folder_taken_while_approval_waits("deny");
    assert!(stderr.contains("The approval is denied"), "{stderr}");
}
