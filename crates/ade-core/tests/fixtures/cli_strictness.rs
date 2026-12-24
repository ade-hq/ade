use super::{
    approvals::{decision, pending, project},
    waiting::in_delegated_scope as delegated,
    writes::start_core,
    *,
};

/// What a command prints that asks the person first, after their yes.
fn allowed(root: &Root, owner: &mut Owner, project: &Value, args: &[&str]) -> String {
    let process = (root.cli(Path::new(CORE), args).args(["--timeout", "30"]))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let card = pending(owner, project);
    decision(owner, &card["id"], "approve");
    let output = process.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    String::from_utf8(output.stdout).unwrap()
}

/// Event: the person says in the chat that the test branch may break, and the PM gives out work
/// for it.
#[test]
fn a_pm_proposes_the_step_of_a_branch_and_gives_a_task_that_branch() {
    if !delegated("strictness::a_pm_proposes_the_step_of_a_branch_and_gives_a_task_that_branch") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project) = project(&root, &mut owner, "alpha");
    git(&repo, &["branch", "try"]);
    let open = [
        "session",
        "open",
        "chat",
        "--project",
        "alpha",
        "--set",
        "pm",
    ];
    allowed(&root, &mut owner, &project, &open);
    let ran = |args: &[&str], exit| {
        let output = result(
            root.cli(Path::new(CORE), args).args(["--session", "chat"]),
            exit,
        );
        String::from_utf8(if exit == 0 {
            output.stdout
        } else {
            output.stderr
        })
        .unwrap()
    };

    assert_eq!(ran(&["strictness", "get"], 0), "");
    let propose = [
        "strictness",
        "set",
        "draft",
        "--branch",
        "try",
        "--why",
        "It may break.",
    ];
    let asked = [&propose[..], &["--session", "chat"]].concat();
    let printed = allowed(&root, &mut owner, &project, &asked);
    assert_eq!(printed, "try\tdraft\n");
    assert_eq!(ran(&["strictness", "get"], 0), "try\tdraft\n");
    // The branch holds the step, so nobody is asked again.
    assert_eq!(ran(&propose, 0), "try\tdraft\n");

    let create = |branch: &str, exit| {
        let args = ["task", "create", "--title", "Banner", "--kind", "routine"];
        let words = [&args[..], &["--target", branch, "--json"]].concat();
        serde_json::from_str::<Value>(ran(&words, exit).lines().last().unwrap()).unwrap()
    };
    let task = create("try", 0)["task"].clone();
    assert_eq!(task["target"], json!({"branch":"try","remote":null}));
    let refused = create("tyr", 1);
    assert_eq!(refused["code"], "not_found", "{refused}");
    let key = task["key"].as_str().unwrap();
    let back = ran(&["task", "update", key, "--target", "none", "--json"], 0);
    let back: Value = serde_json::from_str(back.lines().last().unwrap()).unwrap();
    assert_eq!(back["task"].get("target"), None, "{back}");
}
