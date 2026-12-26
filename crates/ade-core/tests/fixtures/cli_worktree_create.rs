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
