use super::{
    approvals::{complete_open, project},
    *,
};

fn delegated(test: &str) -> bool {
    waiting::in_delegated_scope(&format!("worktree_create::{test}"))
}

fn start(root: &Root) -> (Core<'_>, PathBuf) {
    let core = root.core(Path::new(CORE));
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
    let (_core, parent) = start(&root);
    let output = result(&mut cli(&root, "DEMO-2", &["--json"]), 0);
    let reply = read_json(&output.stdout);
    assert_eq!(reply["worktree"]["task"], "demo-2");
    assert_eq!(reply["worktree"]["branch"], "demo-2");
    assert_eq!(
        Path::new(reply["worktree"]["path"].as_str().unwrap()),
        parent.join("demo-2")
    );
    assert!(parent.join("demo-2/.git").is_file());
}

#[test]
fn occupied_name_is_reported_and_two_creates_get_distinct_folders() {
    if !delegated("occupied_name_is_reported_and_two_creates_get_distinct_folders") {
        return;
    }
    let root = Root::new();
    let (_core, parent) = start(&root);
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
        assert_eq!(
            text.iter()
                .filter(|text| text.contains(path.to_str().unwrap()))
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
    let (_core, parent) = start(&root);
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
    let (_core, _) = start(&root);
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
