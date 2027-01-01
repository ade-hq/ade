use super::{
    approvals::{complete_open, decision, pending, project},
    waiting::in_delegated_scope as delegated,
    writes::{answer, prepare, send, start_core, start_owner},
    *,
};

/// The end of the first message of a team's role in Claude Code's terminal (tasks.md 2.3).
pub(super) const OPEN_WAIT: &str = "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\nWhen it ends, read what it brought and confirm each letter with \"ade mail ack <id>\" or a reply.\nStart it again before you end your turn.";

fn tab(root: &Root, role: &str, args: &[&str], exit: i32) -> Value {
    send(root, role, args);
    let output = answer(root, role);
    assert_eq!(output["status"], exit, "{args:?}: {output}");
    output
}

fn tab_json(root: &Root, role: &str, args: &[&str], exit: i32) -> Value {
    let mut words = args.to_vec();
    words.push("--json");
    let output = tab(root, role, &words, exit);
    let stream = if exit == 0 { "stdout" } else { "stderr" };
    serde_json::from_str(output[stream].as_str().unwrap().lines().last().unwrap()).unwrap()
}

fn write_in_both_formats(root: &Root, role: &str, args: &[&str], expected: &str) -> Value {
    let id = Uuid::now_v7().to_string();
    let mut words = args.to_vec();
    words.extend(["--op-id", &id]);
    let result = tab_json(root, role, &words, 0);
    let plain = tab(root, role, &words, 0);
    assert!(
        plain["stdout"].as_str().unwrap().contains(expected),
        "{plain}"
    );
    assert!(plain["stderr"].as_str().unwrap().contains(&id), "{plain}");
    result
}

fn session(root: &Root, name: &str, args: &[&str]) -> Command {
    let mut command = root.cli(Path::new(CORE), args);
    command.args(["--session", name]);
    command
}

fn open_session(root: &Root, owner: &mut Owner, project: &Value, name: &str, set: &str) {
    let process = root
        .cli(
            Path::new(CORE),
            &[
                "session",
                "open",
                name,
                "--project",
                "alpha",
                "--set",
                set,
                "--timeout",
                "5",
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let card = pending(owner, project);
    decision(owner, &card["id"], "approve");
    let outcome = process.wait_with_output().unwrap();
    assert!(
        outcome.status.success(),
        "{}",
        String::from_utf8_lossy(&outcome.stderr)
    );
}

#[test]
fn solo_sprints_complete_and_replay_through_the_cli_without_a_remote() {
    if !delegated(
        "task_commands::solo_sprints_complete_and_replay_through_the_cli_without_a_remote",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project_id) = project(&root, &mut owner, "alpha");
    assert!(
        result(Command::new("git").current_dir(repo).arg("remote"), 0)
            .stdout
            .is_empty()
    );
    owner.call(
        "project.set_agent_mode",
        json!({"project_id":project_id,"mode":"single"}),
        None,
    );
    open_session(&root, &mut owner, &project_id, "sprint-lead", "lead");
    let run = |args: &[&str]| {
        read_json(&result(session(&root, "sprint-lead", args).arg("--json"), 0).stdout)
    };
    let fault = |args: &[&str]| {
        cli_error(&result(
            session(&root, "sprint-lead", args).arg("--json"),
            1,
        ))
    };
    let create_sprint = |name| {
        run(&[
            "sprint",
            "create",
            "--name",
            name,
            "--start",
            "2026-12-15",
            "--end",
            "2026-12-22",
            "--goal",
            "Ship the draft",
        ])
    };
    let source = create_sprint("December");
    let source_id = source["sprint"]["id"].as_str().unwrap();
    let next = create_sprint("January");
    let next_id = next["sprint"]["id"].as_str().unwrap();
    let edited = run(&[
        "sprint",
        "update",
        next_id,
        "--name",
        "Next sprint",
        "--end",
        "2027-01-05",
        "--clear-goal",
    ]);
    assert_eq!(edited["sprint"]["name"], "Next sprint");
    assert_eq!(edited["sprint"]["end_date"], "2027-01-05");
    assert_eq!(edited["sprint"]["goal"], "");
    let first_page = run(&["sprint", "list", "--limit", "1"]);
    let cursor = first_page["next_before"].as_str().unwrap();
    assert_eq!(first_page["sprints"][0]["id"], cursor);
    let second_page = run(&["sprint", "list", "--before", cursor]);
    assert_ne!(second_page["sprints"][0]["id"], cursor);
    assert!(second_page["next_before"].is_null());

    assert_eq!(
        run(&["sprint", "start", source_id])["sprint"]["state"],
        "active"
    );
    assert_eq!(
        fault(&["sprint", "start", next_id])["details"]["reason"],
        "sprint_already_active"
    );

    let create_task = |title, status| {
        run(&[
            "task",
            "create",
            "--kind",
            "routine",
            "--title",
            title,
            "--board-status",
            status,
            "--sprint",
            source_id,
        ])
    };
    let unfinished = create_task("Publish the draft", "in_progress");
    let done = create_task("Write the draft", "done");
    let unfinished_id = &unfinished["task"]["id"];
    let done_id = &done["task"]["id"];
    let key = unfinished["task"]["key"].as_str().unwrap();
    let done_key = done["task"]["key"].as_str().unwrap();
    let task_ids = |response: &Value, field: &str| {
        response["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task[field].as_str().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let ids = |left: &Value, right: &Value| {
        std::collections::BTreeSet::from([left, right].map(|id| id.as_str().unwrap().to_owned()))
    };
    let stale = |preview: &Value| {
        let token = preview["preview_token"].as_str().unwrap();
        let refusal = fault(&[
            "sprint",
            "complete",
            source_id,
            "--to",
            next_id,
            "--preview",
            token,
        ]);
        assert_eq!(refusal["code"], "conflict");
        assert_eq!(refusal["details"]["reason"], "sprint_preview_changed");
        assert_eq!(refusal["admitted"], false);
        refusal["details"]["preview"].clone()
    };
    let initial = run(&["sprint", "preview", source_id, "--to", next_id]);
    assert_eq!(initial["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(initial["tasks"][0]["task_id"], *unfinished_id);
    let extra = create_task("Check the links", "todo");
    let extra_key = extra["task"]["key"].as_str().unwrap();
    let extra_id = &extra["task"]["id"];
    let expanded = stale(&initial);
    assert_eq!(expanded["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(task_ids(&expanded, "task_id"), ids(unfinished_id, extra_id));
    run(&["task", "archive", extra_key]);
    let archived_journal = run(&["task", "events", extra_key]);
    let refreshed = stale(&expanded);
    assert_eq!(
        refreshed,
        run(&["sprint", "preview", source_id, "--to", next_id])
    );
    assert_eq!(refreshed["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(refreshed["tasks"][0]["task_id"], *unfinished_id);
    assert_eq!(
        run(&["task", "list", "--sprint", source_id])["tasks"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        run(&["task", "list", "--sprint", next_id])["tasks"],
        json!([])
    );
    assert_eq!(
        run(&["sprint", "show", source_id])["sprint"]["state"],
        "active"
    );

    let op_id = Uuid::now_v7().to_string();
    let token = refreshed["preview_token"].as_str().unwrap();
    let complete = [
        "sprint",
        "complete",
        source_id,
        "--to",
        next_id,
        "--preview",
        token,
        "--op-id",
        &op_id,
    ];
    let receipt = run(&complete);
    assert_eq!(receipt["sprint"]["state"], "completed");
    let outcome = &receipt["sprint"]["outcome"];
    assert_eq!(outcome["destination_id"], next_id);
    let snapshot = outcome["tasks"].as_array().unwrap();
    assert_eq!(snapshot.len(), 3);
    for (id, status, disposition) in [
        (done_id, "done", json!({"kind":"done"})),
        (extra_id, "todo", json!({"kind":"archived"})),
        (
            unfinished_id,
            "in_progress",
            json!({"kind":"moved","destination_id":next_id}),
        ),
    ] {
        let row = snapshot.iter().find(|task| task["task_id"] == *id).unwrap();
        assert_eq!(row["status"], status);
        assert_eq!(row["outcome"], disposition);
    }
    let staying = run(&["task", "list", "--sprint", source_id]);
    assert_eq!(staying["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(task_ids(&staying, "id"), ids(done_id, extra_id));
    let plain = result(
        &mut session(&root, "sprint-lead", &["sprint", "show", source_id]),
        0,
    );
    let stdout = String::from_utf8_lossy(&plain.stdout);
    for line in [
        "Write the draft  Done".to_owned(),
        "Check the links  Archived".to_owned(),
        format!("Publish the draft  Moved to {next_id}"),
    ] {
        assert!(stdout.contains(&line), "{stdout}");
    }
    let rolled = run(&["task", "show", key]);
    assert_eq!(rolled["task"]["state"], "open");
    assert!(rolled["task"]["holder"].is_null());
    assert_eq!(rolled["task"]["board"]["status"], "in_progress");
    assert_eq!(rolled["task"]["board"]["sprint_id"], next_id);
    assert_eq!(rolled["task"]["assignments"], json!([]));
    let archived = run(&["task", "show", extra_key]);
    assert!(archived["task"]["board"]["archived_at"].is_string());
    assert_eq!(archived["task"]["board"]["sprint_id"], source_id);
    assert_eq!(run(&["task", "events", extra_key]), archived_journal);
    let journal = run(&["task", "events", key]);
    assert_eq!(
        journal["events"][0]["data"]["fields"],
        json!(["board.sprint_id"])
    );
    assert_eq!(
        journal["events"][0]["by"],
        json!({"kind":"cli","session":"sprint-lead"})
    );
    assert_eq!(journal["events"][0]["data"]["board"]["sprint_id"], next_id);
    assert_eq!(run(&complete), receipt);
    assert_eq!(run(&["task", "events", key]), journal);
    assert_eq!(run(&["task", "events", extra_key]), archived_journal);

    run(&["task", "update", key, "--title", "Publish the revision"]);
    let edited_done = run(&[
        "task",
        "update",
        done_key,
        "--title",
        "Rewrite the draft",
        "--board-status",
        "todo",
    ]);
    assert_eq!(edited_done["task"]["board"]["status"], "todo");
    assert_eq!(
        run(&["sprint", "start", next_id])["sprint"]["state"],
        "active"
    );
    let preview = run(&["sprint", "preview", next_id, "--to", "backlog"]);
    assert_eq!(preview["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(preview["tasks"][0]["task_id"], *unfinished_id);
    let completed_next = run(&[
        "sprint",
        "complete",
        next_id,
        "--to",
        "backlog",
        "--preview",
        preview["preview_token"].as_str().unwrap(),
    ]);
    assert_eq!(
        completed_next["sprint"]["outcome"]["tasks"][0]["outcome"],
        json!({"kind":"moved","destination_id":null})
    );
    let backlog_journal = run(&["task", "events", key]);
    let saved = run(&["sprint", "show", source_id]);
    assert_eq!(&saved["sprint"]["outcome"], outcome);
    assert_eq!(
        saved["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["action"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["created", "started", "completed"]
    );
    assert_eq!(run(&complete), receipt);
    assert!(run(&["task", "show", key])["task"]["board"]["sprint_id"].is_null());
    assert_eq!(run(&["task", "events", key]), backlog_journal);
    assert_eq!(
        run(&["task", "show", extra_key])["task"]["board"]["sprint_id"],
        source_id
    );
    assert_eq!(run(&["task", "events", extra_key]), archived_journal);
}

#[test]
fn solo_board_commands_use_the_project_journal_without_a_remote() {
    if !delegated("task_commands::solo_board_commands_use_the_project_journal_without_a_remote") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project_id) = project(&root, &mut owner, "alpha");
    assert!(
        result(Command::new("git").current_dir(repo).arg("remote"), 0)
            .stdout
            .is_empty()
    );
    owner.call(
        "project.set_agent_mode",
        json!({"project_id":project_id,"mode":"single"}),
        None,
    );
    open_session(&root, &mut owner, &project_id, "board-pm", "pm");
    let run = |args: &[&str]| result(session(&root, "board-pm", args).arg("--json"), 0);
    let fault =
        |args: &[&str]| cli_error(&result(session(&root, "board-pm", args).arg("--json"), 1));

    let person = format!("person:{}", Uuid::now_v7());
    let another = format!("person:{}", Uuid::now_v7());
    let assignees = format!("{person},{another}");
    let missing_role = format!("role:{}", Uuid::now_v7());
    let create = [
        "task",
        "create",
        "--kind",
        "routine",
        "--title",
        "Write a draft",
        "--assignees",
    ];
    let mut invalid = create.to_vec();
    invalid.push(&missing_role);
    let error = fault(&invalid);
    assert_eq!(error["code"], "invalid_argument");
    assert_eq!(error["details"]["pointer"], "/args/board/assignees");

    let mut create = create.to_vec();
    create.push(&assignees);
    let created = read_json(&run(&create).stdout);
    let id = &created["task"]["id"];
    let key = created["task"]["key"].as_str().unwrap();
    assert_eq!(key, "ALPHA-1");
    assert_eq!(
        created["task"]["board"]["assignees"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(created["task"]["board"]["status"], "backlog");
    assert!(created["task"]["holder"].is_null());

    let error = fault(&["task", "update", key, "--parent", key]);
    assert_eq!(error["code"], "invalid_argument");
    assert_eq!(error["details"]["pointer"], "/args/parent_id");
    let planned = read_json(
        &run(&[
            "sprint",
            "create",
            "--name",
            "Writing",
            "--start",
            "2026-12-15",
            "--end",
            "2026-12-22",
        ])
        .stdout,
    );
    let sprint = planned["sprint"]["id"].as_str().unwrap();
    let edited = read_json(
        &run(&[
            "task",
            "update",
            key,
            "--title",
            "Draft revised",
            "--board-status",
            "done",
            "--position",
            "20",
            "--labels",
            r#"["writing"]"#,
            "--sprint",
            sprint,
        ])
        .stdout,
    );
    assert_eq!(edited["task"]["board"]["status"], "done");
    assert_eq!(edited["task"]["board"]["position"], 20);
    assert_eq!(edited["task"]["state"], "open");

    let body = root.temp.path().join("comment.txt");
    fs::write(&body, "  \n").unwrap();
    let comment = ["task", "comment", key, "--body", body.to_str().unwrap()];
    let error = fault(&comment);
    assert_eq!(error["code"], "invalid_argument");
    assert_eq!(error["details"]["pointer"], "/args/body");
    fs::write(&body, "Draft saved locally.").unwrap();
    let mut comment = comment.to_vec();
    let comment_id = Uuid::now_v7().to_string();
    comment.extend(["--op-id", &comment_id]);
    assert_eq!(
        read_json(&run(&comment).stdout),
        read_json(&run(&comment).stdout)
    );

    let filtered = read_json(
        &run(&[
            "task",
            "list",
            "--board-status",
            "done",
            "--label",
            "writing",
            "--assignee",
            &person,
            "--sprint",
            sprint,
            "--active",
        ])
        .stdout,
    );
    assert_eq!(filtered["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(&filtered["tasks"][0]["id"], id);
    let excluded = read_json(&run(&["task", "list", "--label", "different"]).stdout);
    assert_eq!(excluded["tasks"], json!([]));
    let same_id_role = person.replacen("person:", "role:", 1);
    let absent_person = format!("person:{}", Uuid::now_v7());
    let absent_sprint = Uuid::now_v7().to_string();
    for (flag, value) in [
        ("--board-status", "backlog"),
        ("--assignee", same_id_role.as_str()),
        ("--assignee", absent_person.as_str()),
        ("--sprint", absent_sprint.as_str()),
    ] {
        let excluded = read_json(&run(&["task", "list", flag, value]).stdout);
        assert_eq!(excluded["tasks"], json!([]), "{flag} {value}");
    }

    let archived = read_json(&run(&["task", "archive", key]).stdout);
    assert!(archived["task"]["board"]["archived_at"].is_string());
    assert_eq!(archived["task"]["state"], "open");
    let error = fault(&["task", "archive", key]);
    assert_eq!(error["code"], "conflict");
    assert_eq!(error["details"]["reason"], "already_archived");
    let active = read_json(&run(&["task", "list", "--active"]).stdout);
    assert_eq!(active["tasks"], json!([]));
    let archived = read_json(&run(&["task", "list", "--archived"]).stdout);
    assert_eq!(&archived["tasks"][0]["id"], id);

    let second = read_json(
        &run(&[
            "task",
            "create",
            "--kind",
            "routine",
            "--title",
            "Second draft",
        ])
        .stdout,
    );
    let keys = |archive_filter: &[&str]| {
        let mut args = vec!["task", "list"];
        args.extend_from_slice(archive_filter);
        let listed = read_json(&run(&args).stdout);
        let mut keys: Vec<_> = listed["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["key"].as_str().unwrap().to_owned())
            .collect();
        keys.sort();
        keys
    };
    assert_eq!(second["task"]["key"], "ALPHA-2");
    assert_eq!(keys(&["--active"]), ["ALPHA-2"]);
    assert_eq!(keys(&["--archived"]), ["ALPHA-1"]);
    assert_eq!(keys(&[]), ["ALPHA-1", "ALPHA-2"]);

    let history = owner.call("task.events", json!({"task_id":id}), None);
    let events = history["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|event| event["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["updated", "updated", "updated", "created"]
    );
    assert_eq!(events[0]["data"]["fields"], json!(["board.archived_at"]));
    assert_eq!(events[1]["by"], json!({"kind":"cli","session":"board-pm"}));
    assert_eq!(events[1]["data"]["comment"], "Draft saved locally.");

    let cleared = read_json(&run(&["task", "update", key, "--assignees", "none"]).stdout);
    assert_eq!(cleared["task"]["board"]["assignees"], json!([]));
    let shown = read_json(&run(&["task", "show", key]).stdout);
    assert_eq!(shown["task"]["board"]["assignees"], json!([]));
}

#[test]
fn task_and_mail_commands_use_the_real_journal() {
    if !delegated("task_commands::task_and_mail_commands_use_the_real_journal") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    let brief = brief.to_str().unwrap();
    start_owner(&mut owner, &project, &account, "pm", "pm");
    start_owner(&mut owner, &project, &account, "lead", "lead");
    complete_open(&root, &mut owner, &project);

    assert_eq!(
        tab_json(&root, "lead", &["task", "show"], 2)["code"],
        "usage"
    );
    let created = write_in_both_formats(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--key",
            "ALPHA-1",
            "--title",
            "Fixture report",
            "--kind",
            "research",
            "--body",
            brief,
            "--words",
            "Fixture words",
            "--said-at",
            "2025-01-01T00:00:00Z",
            "--source",
            "Fixture",
        ],
        "ALPHA-1",
    );
    assert_eq!(created["task"]["key"], "ALPHA-1");
    let updated = write_in_both_formats(
        &root,
        "pm",
        &[
            "task",
            "update",
            "ALPHA-1",
            "--title",
            "Updated report",
            "--max-rounds",
            "3",
            "--stacked-on",
            "none",
        ],
        "Updated report",
    );
    assert_eq!(updated["task"]["title"], "Updated report");
    let shown = tab_json(&root, "pm", &["task", "show", "ALPHA-1"], 0);
    assert_eq!(shown["task"]["max_review_rounds"], 3);
    assert_eq!(shown["task"]["body"], "fixture brief\n");
    assert_eq!(shown["task"]["words"][0]["text"], "Fixture words");
    let shown = tab(&root, "pm", &["task", "show", "ALPHA-1"], 0);
    assert!(shown["stdout"].as_str().unwrap().contains("fixture brief"));
    let dispatched = write_in_both_formats(
        &root,
        "pm",
        &[
            "task",
            "dispatch",
            "ALPHA-1",
            "--to",
            "session:control-lead",
            "--for",
            "lead",
        ],
        "ALPHA-1",
    );
    assert_eq!(
        dispatched["task"]["holder"]["holder"]["session"],
        "control-lead"
    );
    let reassign_id = Uuid::now_v7().to_string();
    let reassign = [
        "task",
        "reassign",
        "--from",
        "session:control-lead",
        "--to",
        "lead",
        "ALPHA-1",
        "--op-id",
        &reassign_id,
    ];
    let reassigned = result(session(&root, "control-lead", &reassign).arg("--json"), 0);
    assert_eq!(read_json(&reassigned.stdout)["tasks"][0]["key"], "ALPHA-1");
    let plain = result(&mut session(&root, "control-lead", &reassign), 0);
    assert!(String::from_utf8_lossy(&plain.stdout).contains("ALPHA-1"));
    let worker = write_in_both_formats(
        &root,
        "lead",
        &[
            "role",
            "start",
            "worker",
            "--main",
            "--client",
            "claude_code",
            "--account",
            "Fixture",
            "--task",
            "ALPHA-1",
            "--for",
            "work",
        ],
        "worker",
    );
    assert_eq!(worker["role"]["control"]["set"], "worker");
    let mine = tab_json(&root, "worker", &["task", "list", "--mine"], 0);
    assert_eq!(mine["tasks"][0]["key"], "ALPHA-1");
    let mine = tab(&root, "worker", &["task", "list", "--mine"], 0);
    assert!(mine["stdout"].as_str().unwrap().contains("ALPHA-1"));
    assert_eq!(
        tab_json(&root, "worker", &["task", "show"], 0)["task"]["key"],
        "ALPHA-1"
    );
    let refused = tab_json(
        &root,
        "worker",
        &["task", "update", "ALPHA-1", "--title", "Forbidden"],
        3,
    );
    assert_eq!(refused["code"], "permission_denied");

    let queued = tab_json(
        &root,
        "worker",
        &[
            "mail",
            "send",
            "--task",
            "ALPHA-1",
            "--text-file",
            brief,
            "--wait",
            "0",
        ],
        5,
    );
    assert_eq!(queued["outcome"], "unconfirmed");
    let message_id = queued["details"]["message_id"].as_str().unwrap();
    let inbox = tab_json(&root, "lead", &["mail", "inbox"], 0);
    assert!(
        inbox["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["id"] == message_id)
    );
    let plain = tab(&root, "lead", &["mail", "inbox"], 0);
    assert!(plain["stdout"].as_str().unwrap().contains("fixture brief"));
    assert_eq!(
        tab_json(&root, "lead", &["mail", "ack", message_id], 0)["messages"][0]["delivery"]["state"],
        "acked"
    );
    let acked = tab(&root, "lead", &["mail", "ack", message_id], 0);
    assert!(acked["stdout"].as_str().unwrap().contains("acked"));
    for message in inbox["messages"].as_array().unwrap() {
        let id = message["id"].as_str().unwrap();
        if id != message_id {
            tab(&root, "lead", &["mail", "ack", id], 0);
        }
    }

    let mail_id = Uuid::now_v7().to_string();
    let mail = [
        "mail",
        "send",
        "--text-file",
        brief,
        "--wait",
        "5",
        "--op-id",
        &mail_id,
    ];
    let mut json_mail = mail.to_vec();
    json_mail.push("--json");
    send(&root, "worker", &json_mail);
    let delivery = tab_json(&root, "lead", &["event", "wait", "--timeout", "5"], 0);
    let sent = answer(&root, "worker");
    assert_eq!(sent["status"], 0, "{sent}");
    let sent: Value = serde_json::from_str(sent["stdout"].as_str().unwrap()).unwrap();
    let sent_id = sent["message"]["id"].as_str().unwrap();
    assert!(matches!(
        sent["message"]["delivery"]["state"].as_str(),
        Some("delivered" | "acked")
    ));
    assert!(
        delivery["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["id"] == sent_id)
    );
    let plain = tab(&root, "worker", &mail, 0);
    assert!(plain["stdout"].as_str().unwrap().contains(sent_id));

    let oversized = root.temp.path().join("large-report.md");
    fs::write(&oversized, vec![b'x'; 256 * 1024 + 1]).unwrap();
    let missing = root.temp.path().join("absent.md");
    for report in [&oversized, &missing] {
        let output = tab(
            &root,
            "worker",
            &[
                "task",
                "return",
                "--ready",
                "--summary",
                "Invalid",
                "--report",
                report.to_str().unwrap(),
            ],
            2,
        );
        assert!(output["stdout"].as_str().unwrap().is_empty());
        assert!(!output["stderr"].as_str().unwrap().contains("op_id: "));
        assert_eq!(
            tab_json(&root, "worker", &["task", "show"], 0)["task"]["key"],
            "ALPHA-1"
        );
    }
    let returned = write_in_both_formats(
        &root,
        "worker",
        &[
            "task",
            "return",
            "ALPHA-1",
            "--ready",
            "--summary",
            "Fixture finished",
            "--report",
            brief,
            "--all-done",
        ],
        "ALPHA-1",
    );
    let report = returned["task"]["report_id"].as_str().unwrap();
    assert_eq!(
        tab_json(&root, "lead", &["task", "report", report], 0)["text"],
        "fixture brief\n"
    );
    assert!(
        tab(&root, "lead", &["task", "report", report], 0)["stdout"]
            .as_str()
            .unwrap()
            .contains("fixture brief")
    );
    let events = tab_json(&root, "lead", &["task", "events", "ALPHA-1"], 0);
    assert!(
        events["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "returned")
    );
    assert!(
        tab(&root, "lead", &["task", "events", "ALPHA-1"], 0)["stdout"]
            .as_str()
            .unwrap()
            .contains("returned")
    );

    // This command fixture deliberately reuses its worker after reopening the task.
    tab(&root, "lead", &["role", "keep", "worker"], 0);
    let closed = write_in_both_formats(
        &root,
        "lead",
        &["task", "close", "ALPHA-1", "--as", "merged"],
        "missing",
    );
    assert!(closed["close"]["missing"].is_array());
    let closed_list = tab_json(&root, "lead", &["task", "list", "--closed"], 0);
    assert_eq!(closed_list["tasks"][0]["state"], "closed");
    write_in_both_formats(
        &root,
        "lead",
        &[
            "task",
            "reopen",
            "ALPHA-1",
            "--why",
            "Regression",
            "--regression",
        ],
        "ALPHA-1",
    );
    let queued = tab_json(
        &root,
        "lead",
        &[
            "task", "dispatch", "ALPHA-1", "--to", "worker", "--for", "work",
        ],
        0,
    );
    assert_eq!(queued["queued_dispatch"]["state"], "queued");
    assert!(queued.get("assignment_id").is_none());
    let plain = tab(
        &root,
        "lead",
        &["task", "recall", "ALPHA-1", "--why", "Needs clarification"],
        0,
    );
    assert!(plain["stdout"].as_str().unwrap().contains("ALPHA-1"));
    let redispatched = tab_json(
        &root,
        "lead",
        &[
            "task", "dispatch", "ALPHA-1", "--to", "worker", "--for", "work",
        ],
        0,
    );
    assert_eq!(redispatched["queued_dispatch"]["state"], "queued");
    let recalled = tab_json(
        &root,
        "lead",
        &[
            "task",
            "recall",
            "ALPHA-1",
            "--why",
            "An updated brief is needed",
        ],
        0,
    );
    assert_eq!(recalled["queued_dispatch"]["state"], "withdrawn");
    assert_eq!(
        recalled["queued_dispatch"]["op_id"],
        redispatched["queued_dispatch"]["op_id"]
    );
    assert_eq!(recalled["task"]["holder"]["purpose"], "lead");
    assert_eq!(
        tab_json(&root, "lead", &["task", "show", "ALPHA-1"], 0)["task"]["holder"]["purpose"],
        "lead"
    );
}

#[test]
fn linked_research_launch_combines_task_prompt_and_read_only_brief() {
    use std::io::Write as _;

    if !delegated("task_commands::linked_research_launch_combines_task_prompt_and_read_only_brief")
    {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "pm", "pm");
    let tree = tab_json(
        &root,
        "pm",
        &[
            "worktree",
            "create",
            "research-fixture",
            "--branch",
            "research-fixture",
        ],
        0,
    );
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/shop.git",
        ],
    );
    let mut policy =
        owner.call("task.policy.get", json!({"project_id":project}), None)["policy"].clone();
    policy["handin"] =
        json!({"pushed":true,"ci":{"mode":"required","required":[{"check":"quick"}]}});
    let configured = owner.call(
        "task.policy.set",
        json!({"project_id":project,"policy":policy}),
        None,
    );
    assert_eq!(configured["policy"]["handin"], policy["handin"]);
    tab_json(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--key",
            "ALPHA-1",
            "--title",
            "Read the fixture",
            "--kind",
            "research",
        ],
        0,
    );
    let input = root.temp.path().join("research-brief.json");
    fs::write(&input, json!({
        "task":"ALPHA-1","kind":"research","purpose":"work","read_only":true,"commit":false,
        "branch":"research-fixture","base":tree["worktree"]["head"],"destination":"report.md",
        "base_rules":"Read the fixture.","area_rules":"Write the report.","request":"Summarize the fixture.",
        "scope":"Fixture only.","acceptance":"Report the result."
    }).to_string()).unwrap();
    let rendered = result(
        &mut root.cli(
            Path::new(CORE),
            &["task", "brief", "render", "--file", input.to_str().unwrap()],
        ),
        0,
    );
    fs::write(&brief, &rendered.stdout).unwrap();
    let launch = tab_json(
        &root,
        "pm",
        &[
            "role",
            "start",
            "researcher",
            "--worktree",
            "research-fixture",
            "--client",
            "claude_code",
            "--account",
            "Fixture",
            "--task",
            "ALPHA-1",
            "--for",
            "work",
            "--brief",
            brief.to_str().unwrap(),
        ],
        0,
    );
    assert_eq!(
        launch["role"]["control"]["launch"]["state"],
        "brief_running"
    );
    assert_eq!(launch["role"]["worktree_id"], tree["worktree"]["id"]);
    let task = tab_json(&root, "researcher", &["task", "show"], 0);
    assert_eq!(task["task"]["kind"], "research");
    assert_eq!(task["task"]["worktree_id"], tree["worktree"]["id"]);
    assert!(task["task"]["head"].is_null());
    let prompt = fs::read_to_string(root.temp.path().join("researcher.brief")).unwrap();
    assert!(prompt.contains("Your task is ALPHA-1: Read the fixture.\n"));
    assert!(prompt.contains(
        "ade task return ALPHA-1 --ready --summary \"<what changed>\" --report <file> --all-done, or --not-done \"<what>: <why>\" for each thing left out\n"
    ));
    assert!(prompt.contains(
        "task: ALPHA-1\nkind: research\npurpose: work\nread_only: true\ncommit: false\n"
    ));
    let brief = std::str::from_utf8(&rendered.stdout).unwrap().trim_end();
    assert!(prompt.ends_with(&format!("{brief}\n{OPEN_WAIT}")));
    for forbidden in [
        "When you are done, commit.",
        "Push your branch.",
        "ade event wait --ci",
        "--head",
    ] {
        assert!(
            !prompt.contains(forbidden),
            "unexpected research instruction: {forbidden}"
        );
    }
    writeln!(
        std::io::stdout().lock(),
        "linked research launch: combined prompt verified"
    )
    .unwrap();
}

fn ready_report_for_review(root: &Root, brief: &Path) {
    tab_json(
        root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Review report",
            "--kind",
            "research",
            "--key",
            "ALPHA-1",
            "--target",
            "main",
        ],
        0,
    );
    tab_json(
        root,
        "pm",
        &[
            "task", "dispatch", "ALPHA-1", "--to", "author", "--for", "work",
        ],
        0,
    );
    tab_json(
        root,
        "author",
        &[
            "task",
            "return",
            "--ready",
            "--summary",
            "First report",
            "--report",
            brief.to_str().unwrap(),
            "--all-done",
        ],
        0,
    );
}

#[test]
fn planning_holder_can_call_off_an_unassigned_split_review() {
    if !delegated("task_commands::planning_holder_can_call_off_an_unassigned_split_review") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "pm", "pm");
    start_owner(&mut owner, &project, &account, "author", "worker");
    start_owner(&mut owner, &project, &account, "reader", "reviewer");
    ready_report_for_review(&root, &brief);
    let plan = root.temp.path().join("review-plan.json");
    fs::write(&plan, r#"[{"id":"a","scope":"First section","paths":[]},{"id":"b","scope":"Second section","paths":[]}]"#).unwrap();
    let findings = root.temp.path().join("findings.json");
    fs::write(&findings, "[]").unwrap();
    let handout = tab_json(
        &root,
        "pm",
        &[
            "task",
            "dispatch",
            "ALPHA-1",
            "--to",
            "reader",
            "--for",
            "review",
            "--review-part",
            "a",
            "--review-plan",
            plan.to_str().unwrap(),
        ],
        0,
    );
    let report = handout["task"]["report_id"].as_str().unwrap();
    tab_json(
        &root,
        "reader",
        &[
            "review",
            "submit",
            "ALPHA-1",
            "--approve",
            "--of-report",
            report,
            "--findings",
            findings.to_str().unwrap(),
            "--report",
            brief.to_str().unwrap(),
        ],
        0,
    );
    let before = tab_json(&root, "pm", &["task", "show", "ALPHA-1"], 0);
    assert_eq!(before["task"]["review"]["hold"]["parts_left"], 1);
    tab_json(
        &root,
        "pm",
        &[
            "task",
            "recall",
            "ALPHA-1",
            "--split-round",
            "--why",
            "Use a whole review instead",
        ],
        0,
    );
    let after = tab_json(&root, "pm", &["task", "show", "ALPHA-1"], 0);
    assert_eq!(after["task"]["review"]["hold"], Value::Null);
    assert_eq!(after["task"]["review"]["rounds_used"], 1);
    assert_eq!(after["task"]["reviews"], before["task"]["reviews"]);
}

#[test]
fn review_start_overrides_an_explicit_worker_set() {
    if !delegated("task_commands::review_start_overrides_an_explicit_worker_set") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "pm", "pm");
    start_owner(&mut owner, &project, &account, "author", "worker");
    ready_report_for_review(&root, &brief);

    let started = tab(
        &root,
        "pm",
        &[
            "role",
            "start",
            "reviewer",
            "--as",
            "worker",
            "--main",
            "--client",
            "claude_code",
            "--account",
            "Fixture",
            "--task",
            "ALPHA-1",
            "--for",
            "review",
        ],
        0,
    );
    let stdout = started["stdout"].as_str().unwrap();
    assert!(
        stdout.lines().any(|line| line == "Rights: reviewer"),
        "{started}"
    );
    assert_eq!(
        stdout
            .lines()
            .filter(|line| *line == "Started as Reviewer because the assignment is for review.")
            .count(),
        1,
        "{started}"
    );
    let role = tab_json(&root, "pm", &["role", "show", "reviewer"], 0);
    assert_eq!(role["role"]["control"]["set"], "reviewer");
}

#[test]
fn existing_worker_receives_review_strictness_and_keeps_its_set() {
    if !delegated("task_commands::existing_worker_receives_review_strictness_and_keeps_its_set") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "pm", "pm");
    start_owner(&mut owner, &project, &account, "author", "worker");
    let peer = start_owner(&mut owner, &project, &account, "peer", "worker");

    send(
        &root,
        "pm",
        &[
            "strictness",
            "set",
            "fast",
            "--branch",
            "main",
            "--why",
            "The fixture may change quickly.",
            "--timeout",
            "30",
        ],
    );
    let card = pending(&mut owner, &project);
    assert_eq!(card["op"], "strictness.set");
    decision(&mut owner, &card["id"], "approve");
    let set = answer(&root, "pm");
    assert_eq!(set["status"], 0, "{set}");
    ready_report_for_review(&root, &brief);

    let dispatch = tab_json(
        &root,
        "pm",
        &[
            "task", "dispatch", "ALPHA-1", "--to", "peer", "--for", "review",
        ],
        0,
    );
    assert_eq!(
        dispatch["task"]["holder"]["holder"]["role_id"],
        peer["role"]["id"]
    );
    assert_eq!(dispatch["task"]["holder"]["purpose"], "review");
    let role = tab_json(&root, "pm", &["role", "show", "peer"], 0);
    assert_eq!(role["role"]["control"]["set"], "worker");
    let inbox = tab(&root, "peer", &["mail", "inbox"], 0);
    assert!(
        inbox["stdout"]
            .as_str()
            .unwrap()
            .contains("The author worked at fast. Ask for no tests and no extra guards."),
        "{inbox}"
    );
}

/// Event: the person tells the PM that one task may go fast, and the PM names it by its key.
#[test]
fn a_pm_proposes_the_step_of_one_task_by_its_key() {
    if !delegated("task_commands::a_pm_proposes_the_step_of_one_task_by_its_key") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, _) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "pm", "pm");
    tab_json(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Fix the label",
            "--kind",
            "research",
            "--key",
            "ALPHA-1",
        ],
        0,
    );

    send(
        &root,
        "pm",
        &[
            "strictness",
            "set",
            "fast",
            "--task",
            "ALPHA-1",
            "--why",
            "This one may go fast.",
            "--timeout",
            "30",
        ],
    );
    let card = pending(&mut owner, &project);
    assert_eq!(card["op"], "strictness.set");
    let terms = &card["subject"]["terms"]["strictness"];
    assert_eq!(terms["step"], "fast", "{card}");
    assert_eq!(terms["task"]["key"], "ALPHA-1", "{card}");
    assert_eq!(card["subject"]["text"], "This one may go fast.");
    decision(&mut owner, &card["id"], "approve");
    let set = answer(&root, "pm");
    assert_eq!(set["status"], 0, "{set}");

    let shown = tab_json(&root, "pm", &["task", "show", "ALPHA-1"], 0);
    assert_eq!(shown["task"]["strictness"]["step"], "fast", "{shown}");
    assert_eq!(shown["task"]["strictness"]["source"], "task", "{shown}");
}

#[test]
fn report_review_and_commit_merge_commands() {
    if !delegated("task_commands::report_review_and_commit_merge_commands") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (repo, project, account, brief) = prepare(&root, &mut owner);
    let pm = start_owner(&mut owner, &project, &account, "pm", "pm");
    fs::write(root.temp.path().join("worker.active"), "").unwrap();
    let worker = start_owner(&mut owner, &project, &account, "worker", "worker");
    poll(|| {
        let tabs = owner.call("terminal.list", json!({"project_id":project}), None);
        tabs["terminals"].as_array()?.iter().find_map(|tab| {
            (tab["id"] == worker["terminal"]["id"] && tab["agent"]["state"] == "running")
                .then_some(())
        })
    });
    let source = brief.to_str().unwrap();
    let findings = root.temp.path().join("findings.json");
    fs::write(&findings, "not JSON").unwrap();
    let findings = findings.to_str().unwrap();

    tab_json(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Review report",
            "--kind",
            "research",
            "--key",
            "ALPHA-1",
        ],
        0,
    );
    tab_json(
        &root,
        "pm",
        &[
            "task", "dispatch", "ALPHA-1", "--to", "worker", "--for", "work",
        ],
        0,
    );
    let returned = tab_json(
        &root,
        "worker",
        &[
            "task",
            "return",
            "--ready",
            "--summary",
            "First report",
            "--report",
            source,
            "--all-done",
        ],
        0,
    );
    let report = returned["task"]["report_id"].as_str().unwrap();
    let reviewer = tab_json(
        &root,
        "pm",
        &[
            "role",
            "start",
            "reviewer",
            "--main",
            "--client",
            "claude_code",
            "--account",
            "Fixture",
            "--task",
            "ALPHA-1",
            "--for",
            "review",
        ],
        0,
    );
    assert_eq!(reviewer["role"]["control"]["set"], "reviewer");
    let review_prompt = fs::read_to_string(root.temp.path().join("reviewer.brief")).unwrap();
    assert!(review_prompt.contains("ALPHA-1"));
    assert!(review_prompt.contains(&format!("Review the report: ade task report {report}\n")));
    assert!(review_prompt.contains(&format!("--of-report {report} --findings")));
    let submit = [
        "review",
        "submit",
        "--changes",
        "--of-report",
        report,
        "--findings",
        findings,
        "--report",
        source,
    ];
    let invalid = tab(&root, "reviewer", &submit, 2);
    assert!(invalid["stderr"].as_str().unwrap().contains("JSON array"));
    assert!(!invalid["stderr"].as_str().unwrap().contains("op_id: "));
    fs::write(
        findings,
        r#"[{"severity":"blocking","trigger":"observed","text":"Fixture finding"}]"#,
    )
    .unwrap();
    let verdict = tab_json(&root, "reviewer", &submit, 0);
    let review = verdict["receipt_id"].as_str().unwrap();
    let same_maker = [
        "review",
        "allow-same-maker",
        "ALPHA-1",
        "--review",
        review,
        "--why",
        "Fixture",
    ];
    let exception = tab_json(&root, "pm", &same_maker, 1);
    assert_eq!(exception["code"], "not_independent");
    let plain = tab(&root, "pm", &same_maker, 1);
    assert!(
        plain["stderr"]
            .as_str()
            .unwrap()
            .contains("not_independent")
    );
    owner.call(
        "control.overage.set",
        json!({"project_id":project,"account_id":account,"allowed":false}),
        None,
    );
    let retry = tab_json(
        &root,
        "pm",
        &[
            "task", "dispatch", "ALPHA-1", "--to", "worker", "--for", "work",
        ],
        0,
    );
    let dispatch = &retry["queued_dispatch"];
    assert_eq!(dispatch["state"], "queued");
    assert_eq!(dispatch["attempt"], 2);
    assert!(retry.get("assignment_id").is_none());
    fs::write(root.temp.path().join("worker.finish"), b"").unwrap();
    let card = pending(&mut owner, &project);
    assert_eq!(card["op"], "task.dispatch");
    assert_eq!(card["requester"]["role_id"], pm["role"]["id"]);
    decision(&mut owner, &card["id"], "approve");
    let next_generation = worker["terminal"]["generation"].as_u64().unwrap() + 1;
    poll(|| {
        let detail = owner.call(
            "task.get",
            json!({"task":{"task_id":retry["task"]["id"]}}),
            None,
        );
        let settled = detail["task"]["queued_dispatches"]
            .as_array()?
            .iter()
            .find(|entry| entry["op_id"] == dispatch["op_id"])?;
        assert!(
            matches!(settled["state"].as_str(), Some("queued" | "admitted")),
            "{settled}"
        );
        if settled["state"] != "admitted" {
            return None;
        }
        assert_eq!(
            detail["task"]["holder"]["holder"]["role_id"],
            worker["role"]["id"]
        );
        assert_eq!(
            detail["task"]["holder"]["assignment_id"],
            settled["assignment_id"]
        );
        let tabs = owner.call("terminal.list", json!({"project_id":project}), None);
        tabs["terminals"]
            .as_array()?
            .iter()
            .find(|tab| {
                tab["id"] == worker["terminal"]["id"]
                    && tab["generation"] == next_generation
                    && tab["state"] == "running"
                    && tab["agent"]["session"]["verification"] == "verified"
            })
            .map(|tab| assert_eq!(tab["agent"]["session_mode"], "resume"))
    });
    owner.call(
        "control.overage.set",
        json!({"project_id":project,"account_id":account,"allowed":true}),
        None,
    );
    let fix = root.temp.path().join("fixed.md");
    fs::write(&fix, "Updated report\n").unwrap();
    let returned = tab_json(
        &root,
        "worker",
        &[
            "task",
            "return",
            "--ready",
            "--summary",
            "Fixed",
            "--report",
            fix.to_str().unwrap(),
            "--all-done",
        ],
        0,
    );
    let fixed = returned["task"]["report_id"].as_str().unwrap();
    let resolve = [
        "review",
        "resolve",
        "ALPHA-1",
        "F1.1",
        "--fixed-in-report",
        fixed,
    ];
    let plain = tab(&root, "pm", &resolve, 0);
    assert!(plain["stdout"].as_str().unwrap().contains("F1.1"));
    assert_eq!(tab_json(&root, "pm", &resolve, 0)["task"]["key"], "ALPHA-1");
    write_in_both_formats(
        &root,
        "pm",
        &[
            "review",
            "verify-fix",
            "ALPHA-1",
            "--review",
            review,
            "--of-report",
            fixed,
            "--cause",
            "findings",
            "--report",
            source,
        ],
        "Receipt ",
    );

    tab_json(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Commit",
            "--kind",
            "implementation",
            "--key",
            "ALPHA-2",
        ],
        0,
    );
    let tree = tab_json(
        &root,
        "pm",
        &[
            "worktree",
            "create",
            "commit-fixture",
            "--branch",
            "commit-fixture",
        ],
        0,
    );
    let worktree = Path::new(tree["worktree"]["path"].as_str().unwrap());
    fs::write(worktree.join("change.txt"), "Fixture change\n").unwrap();
    git(worktree, &["add", "change.txt"]);
    git(
        worktree,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Fixture change",
        ],
    );
    let head = result(
        Command::new("git")
            .arg("-C")
            .arg(worktree)
            .args(["rev-parse", "HEAD"]),
        0,
    );
    let head = std::str::from_utf8(&head.stdout).unwrap().trim();
    tab_json(
        &root,
        "pm",
        &["task", "update", "ALPHA-2", "--worktree", "commit-fixture"],
        0,
    );
    tab_json(
        &root,
        "pm",
        &[
            "role",
            "start",
            "commit-worker",
            "--worktree",
            "commit-fixture",
            "--client",
            "claude_code",
            "--account",
            "Fixture",
            "--task",
            "ALPHA-2",
            "--for",
            "work",
        ],
        0,
    );
    let stale = tab_json(
        &root,
        "commit-worker",
        &[
            "task",
            "return",
            "--ready",
            "--summary",
            "Stale",
            "--head",
            "0000000000000000000000000000000000000000",
            "--all-done",
        ],
        1,
    );
    assert_eq!(stale["code"], "stale_head");
    tab_json(
        &root,
        "commit-worker",
        &[
            "task",
            "return",
            "--ready",
            "--summary",
            "Done",
            "--head",
            head,
            "--all-done",
        ],
        0,
    );
    let refused = tab(&root, "pm", &["merge", "check", "ALPHA-2", "--json"], 1);
    assert_eq!(
        read_json(refused["stdout"].as_str().unwrap().as_bytes())["check"]["ready"],
        false
    );
    assert!(
        tab(&root, "pm", &["merge", "check", "ALPHA-2"], 1)["stderr"]
            .as_str()
            .unwrap()
            .contains("review_approved")
    );
    tab_json(
        &root,
        "pm",
        &[
            "role",
            "start",
            "commit-reviewer",
            "--worktree",
            "commit-fixture",
            "--client",
            "claude_code",
            "--account",
            "Fixture",
            "--task",
            "ALPHA-2",
            "--for",
            "review",
        ],
        0,
    );
    fs::write(findings, "[]").unwrap();
    write_in_both_formats(
        &root,
        "commit-reviewer",
        &[
            "review",
            "submit",
            "ALPHA-2",
            "--approve",
            "--head",
            head,
            "--findings",
            findings,
            "--report",
            source,
        ],
        "Receipt ",
    );
    let check = tab_json(&root, "pm", &["merge", "check", "ALPHA-2"], 0);
    assert_eq!(check["check"]["ready"], true);
    let approve_id = Uuid::now_v7().to_string();
    let approve = [
        "merge",
        "approve",
        "ALPHA-2",
        "--head",
        head,
        "--op-id",
        &approve_id,
    ];
    let approval = tab(&root, "pm", &approve, 0);
    assert!(
        approval["stdout"]
            .as_str()
            .unwrap()
            .contains(&format!("ALPHA-2 {head}"))
    );
    let approved = tab_json(&root, "pm", &approve, 0);
    assert_eq!(approved["receipt"]["state"], "approved");
    git(&repo, &["merge", "--ff-only", head]);
    let record_id = Uuid::now_v7().to_string();
    let record = [
        "merge", "record", "ALPHA-2", "--commit", head, "--op-id", &record_id,
    ];
    let recorded = tab_json(&root, "pm", &record, 0);
    assert_eq!(recorded["receipt"]["commit"], head);
    assert_eq!(recorded["receipt"]["state"], "merged");
    assert_eq!(recorded["receipt"]["id"], approved["receipt"]["id"]);
    let repeated = tab(&root, "pm", &record, 0);
    assert!(
        repeated["stdout"]
            .as_str()
            .unwrap()
            .contains(&format!("ALPHA-2 {head}"))
    );
}

#[test]
fn event_wait_reconnects_across_core_restart_and_returns_the_hand_in() {
    if !delegated(
        "task_commands::event_wait_reconnects_across_core_restart_and_returns_the_hand_in",
    ) {
        return;
    }
    let root = Root::new();
    let executable = Path::new(CORE);
    let core = root.core(executable);
    let mut owner = core.owner();
    let (_, project) = project(&root, &mut owner, "alpha");
    owner.call(
        "project.set_agent_mode",
        json!({"project_id":project,"mode":"team"}),
        None,
    );
    complete_open(&root, &mut owner, &project);
    open_session(&root, &mut owner, &project, "control-pm", "pm");
    assert_eq!(
        result(
            &mut session(&root, "control-pm", &["event", "wait", "--timeout", "0"]),
            0
        )
        .stdout,
        b"deadline\n"
    );
    result(
        &mut session(
            &root,
            "control-pm",
            &[
                "task", "create", "--key", "ALPHA-1", "--title", "Restart", "--kind", "research",
            ],
        ),
        0,
    );
    result(
        &mut session(
            &root,
            "control-pm",
            &[
                "task",
                "dispatch",
                "ALPHA-1",
                "--to",
                "session:control-lead",
                "--for",
                "lead",
            ],
        ),
        0,
    );
    let task = read_json(
        &result(
            &mut session(&root, "control-pm", &["task", "show", "ALPHA-1", "--json"]),
            0,
        )
        .stdout,
    );

    // A request on the same lane after the probe proves the probe parked. The
    // CLI must then replace it before we stop the first core.
    let runtime = runtime();
    let stream = runtime
        .block_on(root.platform.ipc.connect(BOUND))
        .unwrap()
        .stream;
    let mut probe = Owner {
        stream,
        runtime,
        id: 0,
    };
    let proof =
        fs::read_to_string(root.platform.paths.dirs().state.join("cli/control-pm")).unwrap();
    probe.send(&json!({"t":"hello","protocol":{"versions":[1]},
        "client":{"name":"ade-test","version":"1"},
        "features":["agents","accounts","usage","control","tasks"],
        "auth":{"scheme":"cli-approval","proof":proof}}));
    let welcome = probe.receive();
    assert_eq!(welcome["t"], "welcome");
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature == "tasks")
    );
    probe.send(&json!({"t":"req","id":41,"op":"event.wait","args":{
        "for":[{"kind":"task","task_id":task["task"]["id"]}],"wait_ms":20000
    }}));
    probe.send(&json!({"t":"req","id":42,"op":"control.context","args":{}}));
    let barrier = probe.receive();
    assert_eq!(barrier["id"], 42, "{barrier}");
    assert_eq!(barrier["ok"], true, "{barrier}");
    let started = Instant::now();
    let waiter = session(
        &root,
        "control-pm",
        &[
            "event",
            "wait",
            "--task",
            "ALPHA-1",
            "--no-mail",
            "--timeout",
            "20",
        ],
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    let replaced = probe.receive();
    assert_eq!(replaced["result"]["state"], "replaced", "{replaced}");
    drop(probe);
    drop(owner);
    drop(core);
    let restarted = root.core(executable);
    let _ready = restarted.owner();
    result(
        &mut session(
            &root,
            "control-lead",
            &[
                "task",
                "return",
                "ALPHA-1",
                "--blocked",
                "--summary",
                "Returned after restart",
            ],
        ),
        0,
    );
    let reply = waiter.wait_with_output().unwrap();
    assert!(
        reply.status.success(),
        "{}",
        String::from_utf8_lossy(&reply.stderr)
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    let output = String::from_utf8(reply.stdout).unwrap();
    assert!(
        output.contains("hand_in ALPHA-1 lead attempt 1 blocked"),
        "{output}"
    );
    assert!(output.contains("Returned after restart"), "{output}");
    drop(restarted);
    let no_core = result(
        &mut session(
            &root,
            "control-pm",
            &["event", "wait", "--timeout", "0", "--json"],
        ),
        7,
    );
    assert_eq!(read_json(&no_core.stderr)["code"], "core_not_running");
}

mod first_worker {
    use super::*;

    const LEAD: &str = "rehearsal-lead";
    const ROLE: &str = "first-worker";
    const TASK: &str = "rehearsal";
    const MODEL: &str = "sonnet";
    const EFFORT: &str = "high";
    const BRIEF: &str = "Run ade context and put the answer into the report.\n";
    const READY: &str = "Ready: first-worker";

    // The client follows the brief through the CLI installed in its tab. It uses the
    // generated Claude hooks and transcript that the real adapter expects.
    const CLIENT: &str = r#"
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { dirname, join } from "node:path";

const args = process.argv.slice(2);
if (args[0] === "--version") {
  console.log("2.1.341 (Claude Code)");
  process.exit(0);
}
const home = process.env.CLAUDE_CONFIG_DIR;
if (args[0] === "auth") {
  console.log(JSON.stringify({ authMethod: "claude.ai", configDirectory: home }));
  process.exit(0);
}
const dir = process.env.ADE_FIRST_WORKER_FIXTURE;
const option = (flag) => args[args.indexOf(flag) + 1];
const mode = fs.readFileSync(join(dir, "client-mode"), "utf8");
if (mode === "exit") {
  console.log("Fixture exited before the brief");
  process.exit(17);
}
if (mode === "stalled") console.log("Fixture startup stalled");
if (mode === "trust") console.log("Do you trust the files in this folder?");
while (mode === "stalled" || (mode === "trust" && !fs.existsSync(join(dir, "trust.accepted")))) {
  await new Promise((resolve) => setTimeout(resolve, 20));
}

const settings = JSON.parse(fs.readFileSync(option("--settings"), "utf8"));
const sessionId = option("--session-id");
const transcript = join(home, "projects", "fixture", sessionId + ".jsonl");
fs.mkdirSync(dirname(transcript), { recursive: true });
fs.closeSync(fs.openSync(transcript, "a"));
function hook(event, fields) {
  const command = settings.hooks[event][0].hooks[0].command;
  const run = spawnSync(command, {
    shell: true,
    input: JSON.stringify({
      hook_event_name: event,
      session_id: sessionId,
      transcript_path: transcript,
      cwd: process.cwd(),
      ...fields,
    }),
    encoding: "utf8",
    timeout: 5_000,
  });
  if (run.status !== 0) throw new Error(event + " hook failed");
}
const brief = option("--");
hook("SessionStart", { source: "startup" });
hook("UserPromptSubmit", { prompt: brief, permission_mode: "default" });
const run = spawnSync(process.env.ADE_CLI, ["context", "--json"], {
  encoding: "utf8",
  timeout: 5_000,
});
if (run.status !== 0) throw new Error("ade context failed: " + run.stderr);
if (mode === "late-report") {
  while (!fs.existsSync(join(dir, "report.release"))) {
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}
const context = JSON.parse(run.stdout);
const report = {
  context, cwd: process.cwd(), brief, model: option("--model"), effort: option("--effort"),
};
const target = join(dir, "worker.report");
fs.writeFileSync(target + ".tmp", JSON.stringify(report) + "\nReady: first-worker\n");
fs.renameSync(target + ".tmp", target);
hook("Stop", { stop_hook_active: false });
hook("Notification", { notification_type: "idle_prompt" });
setInterval(() => {}, 30_000);
"#;

    fn setup<'a>(root: &'a Root, mode: &str, fault: Option<&str>) -> (Core<'a>, PathBuf, Value) {
        let dir = root.temp.path();
        fs::write(dir.join("client-mode"), mode).unwrap();
        let script = dir.join("first-worker.mjs");
        fs::write(&script, CLIENT).unwrap();
        let home = dir.join("fixture-home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let node = String::from_utf8(result(Command::new("which").arg("node"), 0).stdout).unwrap();
        ade_platform::fixture_fs::write_script(
            &bin.join("claude"),
            &format!(
                "#!/bin/sh\n{}exec {:?} {:?} \"$@\"\n",
                crate::claude_answers::script(),
                node.trim(),
                script
            ),
            0o700,
        )
        .unwrap();
        for name in [".bash_profile", ".bashrc", ".profile"] {
            fs::write(home.join(name), "export PATH=\"$HOME/bin:$PATH\"\n").unwrap();
        }
        let mut command = root.core_command(Path::new(CORE));
        command
            .env("HOME", home)
            .env(
                "PATH",
                std::env::join_paths([bin, "/usr/bin".into(), "/bin".into()]).unwrap(),
            )
            .env("ADE_FIRST_WORKER_FIXTURE", dir);
        if let Some(fault) = fault {
            command.env("ADE_TEST_CREATE_FAULT", fault);
        }
        let core = Core {
            root,
            child: command.spawn().unwrap(),
        };
        let mut owner = core.owner();
        let (repo, project, account, brief) = prepare(root, &mut owner);
        fs::write(brief, BRIEF).unwrap();

        open_session(root, &mut owner, &project, LEAD, "lead");
        let context = read(root, &["context"]);
        assert_eq!(context["project"]["id"], project);
        assert_eq!(context["project"]["key"], "alpha");
        assert_eq!(context["project"]["agent_mode"], "team");
        assert_eq!(context["principal"]["session"], LEAD);
        assert_eq!(context["principal"]["set"], "lead");
        let limits = read(root, &["limits"]);
        assert!(
            limits["accounts"].as_array().unwrap().iter().any(|row| {
                row["label"] == "Fixture"
                    && row["account_id"] == account
                    && row["client"] == "claude_code"
            }),
            "{limits}"
        );
        let created = read(root, &["worktree", "create", TASK, "--base", "main"]);
        let tree = &created["worktree"];
        let head = result(
            Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(["rev-parse", "main"]),
            0,
        );
        assert_eq!(created["base_ref"], "main");
        assert_eq!(
            tree["base_commit"],
            String::from_utf8(head.stdout).unwrap().trim()
        );
        Uuid::parse_str(tree["id"].as_str().unwrap()).unwrap();
        let path = PathBuf::from(tree["path"].as_str().unwrap());
        assert!(path.join(".git").is_file(), "{tree}");
        (core, path, project)
    }

    fn command(root: &Root, args: &[&str]) -> Command {
        let cli = root.platform.paths.dirs().data.join("bin/ade");
        let mut command = root.cli(&cli, args);
        command.args(["--session", LEAD, "--json"]);
        command
    }

    fn read(root: &Root, args: &[&str]) -> Value {
        read_json(&result(&mut command(root, args), 0).stdout)
    }

    fn start(root: &Root, account: &str) -> Command {
        command(
            root,
            &[
                "role",
                "start",
                ROLE,
                "--worktree",
                TASK,
                "--client",
                "claude_code",
                "--account",
                account,
                "--model",
                MODEL,
                "--effort",
                EFFORT,
                "--brief",
                root.temp.path().join("brief.txt").to_str().unwrap(),
            ],
        )
    }

    fn stop(root: &Root, generation: &Value) -> Command {
        let generation = generation
            .as_u64()
            .expect("terminal generation")
            .to_string();
        command(root, &["role", "stop", ROLE, "--generation", &generation])
    }

    fn operation_id(output: &Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let id = stderr
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("op_id: "))
            .unwrap_or_else(|| panic!("missing first-line operation id: {stderr}"));
        Uuid::parse_str(id).unwrap();
        id.to_owned()
    }

    fn wait_for(root: &Root, condition: &str) -> Value {
        read(
            root,
            &[
                "terminal",
                "wait",
                ROLE,
                "--until",
                condition,
                "--timeout",
                "10",
            ],
        )
    }

    fn report(root: &Root, path: &Path, project: &Value, launch: &Value) {
        let body = poll(|| fs::read_to_string(root.temp.path().join("worker.report")).ok());
        let (context, ready) = body.split_once('\n').unwrap();
        assert_eq!(ready.trim_end(), READY);
        let report: Value = serde_json::from_str(context).unwrap();
        let context = &report["context"];
        assert_eq!(context["principal"]["kind"], "role");
        assert_eq!(context["principal"]["set"], "worker");
        assert_eq!(context["project"]["id"], *project);
        assert_eq!(context["role"]["key"], ROLE);
        assert_eq!(context["role"]["id"], launch["role"]["id"]);
        assert_eq!(
            context["principal"]["generation"],
            launch["terminal"]["generation"]
        );
        assert_eq!(report["cwd"], path.to_str().unwrap());
        assert_eq!(report["brief"], format!("{BRIEF}{}", super::OPEN_WAIT));
        assert_eq!(report["model"], MODEL);
        assert_eq!(report["effort"], EFFORT);
    }

    fn show(root: &Root) -> Value {
        read(root, &["role", "show", ROLE])
    }

    fn stopped(output: &Output, generation: &Value) -> Value {
        let stop = read_json(&output.stdout);
        assert_eq!(stop["terminal"]["generation"], *generation);
        assert_eq!(stop["terminal"]["state"], "exited");
        assert_eq!(stop["terminal"]["survivors"], "none");
        stop
    }

    async fn frame(stream: &mut dyn IpcStream) -> Vec<u8> {
        let mut length = [0; 4];
        stream.read_exact(&mut length).await.unwrap();
        let len = u32::from_be_bytes(length) as usize;
        assert!((1..=1024 * 1024).contains(&len));
        let mut frame = vec![0; len + length.len()];
        frame[..4].copy_from_slice(&length);
        stream.read_exact(&mut frame[4..]).await.unwrap();
        assert_eq!(frame[4], 0);
        frame
    }

    fn lose_reply(root: &Root, request: &mut Command, operation: &str) -> String {
        // Only the outside CLI uses the relay socket. It still uses the original
        // session proof, and the client hooks keep their direct core connection.
        let relay = Root::new();
        ade_platform::fixture_fs::link_directory(
            &root.platform.paths.dirs().state,
            &relay.platform.paths.dirs().state,
        )
        .unwrap();
        let runtime = runtime();
        let guard = relay.platform.lifetime.acquire_instance().unwrap();
        let mut listener = {
            let _enter = runtime.enter();
            relay.platform.ipc.bind(&guard).unwrap()
        };
        let child = request
            .env("ADE_TEST_HOOK_ROOT", relay.temp.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        runtime.block_on(async {
            timeout(BOUND, async {
                let mut client = listener.accept().await.unwrap().stream;
                drop(listener);
                let mut core = root.platform.ipc.connect(BOUND).await.unwrap().stream;
                loop {
                    let request = frame(client.as_mut()).await;
                    let request_value = read_json(&request[5..]);
                    core.write_all(&request).await.unwrap();
                    let reply = frame(core.as_mut()).await;
                    if request_value["op"] == operation {
                        assert_eq!(read_json(&reply[5..])["ok"], true, "{operation}");
                        break;
                    }
                    client.write_all(&reply).await.unwrap();
                }
            })
            .await
            .expect("the relay did not see the operation settle");
        });
        // Retry connections cannot reach the core until the CLI returns unknown.
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(5));
        let id = operation_id(&output);
        let error = cli_error(&output);
        assert_eq!(error["outcome"], "unknown");
        assert_eq!(error["details"]["op_id"], id);
        assert!(output.stdout.is_empty());

        let absent = result(
            command(root, &["operation", &id]).env("ADE_TEST_HOOK_ROOT", relay.temp.path()),
            7,
        );
        assert_eq!(cli_error(&absent)["code"], "core_not_running");
        id
    }

    #[test]
    fn first_worker_reports_and_is_reaped() {
        if !delegated("task_commands::first_worker::first_worker_reports_and_is_reaped") {
            return;
        }
        let root = Root::new();
        let (_core, path, project) = setup(&root, "ready", None);
        let output = result(&mut start(&root, "Fixture"), 0);
        operation_id(&output);
        let launch = read_json(&output.stdout);
        assert_eq!(
            launch["role"]["control"]["launch"]["state"],
            "brief_running"
        );
        assert_eq!(launch["terminal"]["cwd"], path.to_str().unwrap());
        report(&root, &path, &project, &launch);
        wait_for(&root, "at_rest");
        let reap = read(&root, &["role", "reap", ROLE]);
        assert_eq!(reap["reaped"][0]["role_id"], launch["role"]["id"]);
        assert_eq!(read(&root, &["role", "list"])["roles"], json!([]));
        assert!(path.is_dir());
        read(&root, &["worktree", "remove", TASK]);
        assert!(!path.exists());
    }

    #[test]
    fn first_worker_unknown_start_resolves_before_waiting() {
        if !delegated(
            "task_commands::first_worker::first_worker_unknown_start_resolves_before_waiting",
        ) {
            return;
        }
        let root = Root::new();
        let (_core, _, _) = setup(&root, "ready", None);
        let id = lose_reply(&root, &mut start(&root, "Fixture"), "agent.start");
        let receipt = read(&root, &["operation", &id]);
        assert_eq!(receipt["operation"]["state"], "succeeded");
        let launch = &receipt["operation"]["result"];
        let settled = wait_for(&root, "launch_settled");
        assert_eq!(settled["tabs"][0]["terminal_id"], launch["terminal"]["id"]);
        assert_eq!(
            settled["tabs"][0]["generation"],
            launch["terminal"]["generation"]
        );
        assert_eq!(settled["tabs"][0]["launch"]["state"], "brief_running");
        assert_eq!(
            read(&root, &["role", "list"])["roles"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn first_worker_unverified_trust_can_be_answered() {
        if !delegated("task_commands::first_worker::first_worker_unverified_trust_can_be_answered")
        {
            return;
        }
        let root = Root::new();
        let (_core, path, project) = setup(&root, "trust", None);
        let launch = read_json(&result(&mut start(&root, "Fixture"), 5).stdout);
        assert_eq!(launch["outcome"], "unverified");
        assert_eq!(launch["role"]["control"]["launch"]["reason"], "no_report");
        let screen = read(&root, &["terminal", "read", ROLE]);
        assert!(
            screen["lines"]
                .to_string()
                .contains("Do you trust the files"),
            "{screen}"
        );
        assert!(!root.temp.path().join("worker.report").exists());

        // The owner answers the simulated dialog. The CLI only reads and waits.
        fs::write(root.temp.path().join("trust.accepted"), b"").unwrap();
        let waiting = wait_for(&root, "brief_running");
        assert_eq!(
            waiting["tabs"][0]["generation"],
            launch["terminal"]["generation"]
        );
        assert_eq!(waiting["tabs"][0]["launch"]["state"], "brief_running");
        report(&root, &path, &project, &launch);
    }

    #[test]
    fn first_worker_stalled_or_exited_needs_stop_proof() {
        if !delegated(
            "task_commands::first_worker::first_worker_stalled_or_exited_needs_stop_proof",
        ) {
            return;
        }
        for (mode, exit, state, message) in [
            ("exit", 1, "exited", "Fixture exited before the brief"),
            ("stalled", 5, "unverified", "Fixture startup stalled"),
        ] {
            let root = Root::new();
            let (_core, path, _) = setup(&root, mode, None);
            let output = result(&mut start(&root, "Fixture"), exit);
            let launch = read_json(&output.stdout);
            assert_eq!(launch["role"]["control"]["launch"]["state"], state);
            let screen = read(&root, &["terminal", "read", ROLE]);
            assert!(screen["lines"].to_string().contains(message), "{screen}");
            assert!(!root.temp.path().join("worker.report").exists());
            let generation = &launch["terminal"]["generation"];
            stopped(&result(&mut stop(&root, generation), 0), generation);
            assert!(!root.temp.path().join("worker.report").exists());
            // Stand in for the outside launcher with a command in the same checkout.
            let fallback = result(Command::new("pwd").current_dir(&path), 0);
            assert_eq!(
                String::from_utf8(fallback.stdout).unwrap().trim_end(),
                path.to_str().unwrap()
            );
            read(&root, &["role", "remove", ROLE]);
            assert_eq!(read(&root, &["role", "list"])["roles"], json!([]));
        }
    }

    #[test]
    fn first_worker_failed_receipt_still_names_a_generation() {
        if !delegated(
            "task_commands::first_worker::first_worker_failed_receipt_still_names_a_generation",
        ) {
            return;
        }
        let root = Root::new();
        let (_core, _, _) = setup(&root, "ready", Some("spawn=fail"));
        let failed = result(&mut start(&root, "Fixture"), 1);
        let id = operation_id(&failed);
        let error = cli_error(&failed);
        assert_eq!(error["code"], "spawn_failed");
        assert_eq!(error["admitted"], true);
        let receipt = read(&root, &["operation", &id]);
        assert_eq!(receipt["operation"]["state"], "failed");
        assert_eq!(receipt["operation"]["error"]["code"], "spawn_failed");
        let launch = show(&root);
        let generation = &launch["terminal"]["generation"];
        assert_eq!(launch["terminal"]["state"], "exited");
        let proof = stopped(&result(&mut stop(&root, generation), 0), generation);
        assert_eq!(proof["outcome"], "already_exited");
    }

    #[test]
    fn first_worker_refusals_distinguish_running_from_not_admitted() {
        if !delegated(
            "task_commands::first_worker::first_worker_refusals_distinguish_running_from_not_admitted",
        ) {
            return;
        }
        let root = Root::new();
        let (_core, _, _) = setup(&root, "ready", None);
        let missing = result(&mut start(&root, "Missing fixture"), 1);
        let error = cli_error(&missing);
        assert_eq!(error["code"], "not_found");
        assert_eq!(error["admitted"], false);
        assert_eq!(read(&root, &["role", "list"])["roles"], json!([]));
        assert!(!root.temp.path().join("worker.report").exists());

        let started = read_json(&result(&mut start(&root, "Fixture"), 0).stdout);
        let running = result(&mut start(&root, "Fixture"), 1);
        let error = cli_error(&running);
        assert_eq!(error["code"], "role_running");
        assert_eq!(error["admitted"], false);
        let existing = show(&root);
        assert_eq!(existing["terminal"]["id"], started["terminal"]["id"]);
        assert_eq!(
            existing["terminal"]["generation"],
            started["terminal"]["generation"]
        );
        assert_eq!(
            existing["role"]["control"]["launch"]["state"],
            "brief_running"
        );
    }

    #[test]
    fn first_worker_unknown_stop_stays_pending_until_receipt_proves_it() {
        if !delegated(
            "task_commands::first_worker::first_worker_unknown_stop_stays_pending_until_receipt_proves_it",
        ) {
            return;
        }
        let root = Root::new();
        let (_core, path, project) = setup(&root, "late-report", None);
        let launch = read_json(&result(&mut start(&root, "Fixture"), 0).stdout);
        let generation = &launch["terminal"]["generation"];
        assert!(!root.temp.path().join("worker.report").exists());

        // Deliver the report after the initial check, before the stop receipt is read.
        fs::write(root.temp.path().join("report.release"), b"").unwrap();
        poll(|| {
            root.temp
                .path()
                .join("worker.report")
                .is_file()
                .then_some(())
        });
        let stop_id = lose_reply(&root, &mut stop(&root, generation), "agent.stop");
        let receipt = read(&root, &["operation", &stop_id]);
        assert_eq!(receipt["operation"]["state"], "succeeded");
        let proof = &receipt["operation"]["result"];
        assert_eq!(proof["terminal"]["generation"], *generation);
        assert_eq!(proof["terminal"]["survivors"], "none");
        report(&root, &path, &project, &launch);
        assert_eq!(show(&root)["role"]["id"], launch["role"]["id"]);
    }

    #[test]
    fn first_worker_survivors_need_recheck_and_stale_generation_cannot_stop() {
        if !delegated(
            "task_commands::first_worker::first_worker_survivors_need_recheck_and_stale_generation_cannot_stop",
        ) {
            return;
        }
        let root = Root::new();
        let (_core, path, _) = setup(&root, "ready", None);
        let first = read_json(&result(&mut start(&root, "Fixture"), 0).stdout);
        let first_generation = &first["terminal"]["generation"];
        stopped(
            &result(&mut stop(&root, first_generation), 0),
            first_generation,
        );

        // Model a conservative record from a previous boot. Worktree list can
        // clear it using the current boot id without leaving a process behind.
        let db = rusqlite::Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3"))
            .unwrap();
        db.busy_timeout(BOUND).unwrap();
        assert_eq!(
            db.execute(
                "UPDATE generations SET survivors = 'possible', tree = NULL, boot = ?3
             WHERE terminal_id = ?1 AND n = ?2 AND state = 'ended'",
                rusqlite::params![
                    first["terminal"]["id"].as_str().unwrap(),
                    first_generation.as_i64().unwrap(),
                    Uuid::now_v7().to_string()
                ],
            )
            .unwrap(),
            1
        );
        let uncertain = result(&mut stop(&root, first_generation), 5);
        assert_eq!(cli_error(&uncertain)["code"], "survivors");
        assert_eq!(
            read_json(&uncertain.stdout)["terminal"]["survivors"],
            "possible"
        );
        assert!(path.is_dir());
        read(&root, &["worktree", "list"]);
        stopped(
            &result(&mut stop(&root, first_generation), 0),
            first_generation,
        );

        let second = read_json(&result(&mut start(&root, "Fixture"), 0).stdout);
        let second_generation = &second["terminal"]["generation"];
        assert_eq!(
            second_generation.as_u64(),
            first_generation.as_u64().map(|n| n + 1)
        );
        let stale = result(&mut stop(&root, first_generation), 1);
        assert_eq!(cli_error(&stale)["code"], "generation_mismatch");
        let current = show(&root);
        assert_eq!(current["terminal"]["generation"], *second_generation);
        assert_eq!(current["terminal"]["state"], "running");
        stopped(
            &result(&mut stop(&root, second_generation), 0),
            second_generation,
        );
    }
}

/// Dispatch to a running turn keeps its generation and tells the caller it is waiting.
#[test]
fn dispatch_during_a_turn_prints_that_the_task_is_waiting() {
    if !delegated("task_commands::dispatch_during_a_turn_prints_that_the_task_is_waiting") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, _) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "pm", "pm");
    let worker = start_owner(&mut owner, &project, &account, "dispatch-in-turn", "worker");
    let terminal = &worker["terminal"]["id"];
    poll(|| {
        let list = owner.call("terminal.list", json!({"project_id":project}), None);
        list["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tab| &tab["id"] == terminal && tab["agent"]["state"] == "running")
            .then_some(())
    });
    tab(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Read the example",
            "--kind",
            "research",
            "--key",
            "ALPHA-1",
        ],
        0,
    );
    let output = tab(
        &root,
        "pm",
        &[
            "task",
            "dispatch",
            "ALPHA-1",
            "--to",
            "dispatch-in-turn",
            "--for",
            "work",
            "--note",
            "Check the example",
        ],
        0,
    );
    assert!(
        output["stdout"].as_str().unwrap().contains(
            "Dispatched ALPHA-1 to dispatch-in-turn. Waiting for its current turn to finish."
        ),
        "dispatch did not say that the task is waiting: {output}"
    );
    assert!(
        !output["stdout"]
            .as_str()
            .unwrap()
            .contains("will not read it on its own"),
        "dispatch warned during an active turn: {output}"
    );
    let inbox = tab_json(&root, "dispatch-in-turn", &["mail", "inbox"], 0);
    let dispatched = inbox["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|mail| {
            mail["notice"]["event"] == "dispatched"
                && mail["text"].as_str().unwrap().contains("Check the example")
        })
        .count();
    assert_eq!(dispatched, 1, "{inbox}");
    let list = owner.call("terminal.list", json!({"project_id":project}), None);
    assert!(list["terminals"].as_array().unwrap().iter().any(|tab| {
        &tab["id"] == terminal && tab["generation"] == worker["terminal"]["generation"]
    }));
}

/// Event: the agent forgets the answer, and quoting its own summary again is where it would fail.
#[test]
fn a_return_without_an_answer_prints_commands_that_pass_as_printed() {
    if !delegated("task_commands::a_return_without_an_answer_prints_commands_that_pass_as_printed")
    {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_repo, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "pm", "pm");
    let said = "A search, and \"next\" on every page.";
    // A worker stops after its return, so each answer has its own.
    for (worker, key, answer, first_line) in [
        (
            "worker-1",
            "ALPHA-1",
            "--not-done",
            "Not done: <what>: <why>\n",
        ),
        ("worker-2", "ALPHA-2", "--all-done", "Not done: nothing\n"),
    ] {
        start_owner(&mut owner, &project, &account, worker, "worker");
        let create = [
            "task",
            "create",
            "--title",
            "Search",
            "--kind",
            "research",
            "--key",
            key,
            "--words",
            said,
            "--said-at",
            "2026-01-05T10:00:00Z",
            "--source",
            "The chat",
        ];
        tab(&root, "pm", &create, 0);
        let dispatch = ["task", "dispatch", key, "--to", worker, "--for", "work"];
        tab(&root, "pm", &dispatch, 0);
        let silent = [
            "task",
            "return",
            "--ready",
            "--summary",
            "Paging: \"next\" isn't there, $HOME stays",
            "--report",
            brief.to_str().unwrap(),
        ];
        let refused = tab(&root, worker, &silent, 1);
        let printed: Vec<_> = refused["stderr"]
            .as_str()
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("  ade "))
            .collect();
        assert_eq!(printed.len(), 2, "{refused}");
        let line = printed
            .iter()
            .find(|line| line.contains(answer))
            .expect("one command for each answer");
        let read = result(
            Command::new("sh").args(["-c", &format!("printf '%s\\n' {line}")]),
            0,
        );
        let read = String::from_utf8(read.stdout).unwrap();
        let words: Vec<_> = read.lines().collect();
        assert_eq!(words[..silent.len()], silent);
        tab(&root, worker, &words, 0);
        let shown = tab(&root, "pm", &["task", "show", key], 0);
        let shown = shown["stdout"].as_str().unwrap();
        assert!(shown.starts_with(first_line), "{shown}");
        assert!(shown.contains(said), "{shown}");
    }
}

fn printed_resume_delivers_the_existing_assignment(client: &str, planned: bool) {
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, claude, _) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &claude, "pm", "pm");
    let mut db =
        rusqlite::Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    db.busy_timeout(BOUND).unwrap();
    let codex_session = Uuid::now_v7().to_string();
    let (key, worker) = if client == "claude_code" {
        let key = "dispatch-claude";
        (
            key,
            start_owner(&mut owner, &project, &claude, key, "worker"),
        )
    } else {
        let key = "dispatch-codex";
        let home = root.temp.path().join("codex-dispatch-home");
        fs::create_dir_all(&home).unwrap();
        fs::write(
            root.temp.path().join("dispatch-codex-session"),
            &codex_session,
        )
        .unwrap();
        let account = owner.call(
            "account.register",
            json!({"client":"codex","kind":"subscription","path":home,"label":"Codex fixture"}),
            Some(Uuid::now_v7()),
        );
        let id = &account["account"]["id"];
        owner.call(
            "control.overage.set",
            json!({"project_id":project,"account_id":id,"allowed":true}),
            None,
        );
        let worker = owner.call(
            "agent.start",
            json!({"project_id":project,"role":{"key":key,"title":key},"client":"codex",
                "account_id":id,"cwd":{"kind":"project"},"control":{"set":"worker"}}),
            Some(Uuid::now_v7()),
        );
        (key, worker)
    };
    let terminal = &worker["terminal"]["id"];
    let observed = |owner: &mut Owner| {
        let list = owner.call("terminal.list", json!({"project_id":project}), None);
        list["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| &tab["id"] == terminal)
            .unwrap()
            .clone()
    };
    if client == "codex" {
        // The script writes the rollout; native Codex hook authentication is covered
        // in dispatch_wake. Seed only the already-run source's verified ID here.
        poll(|| {
            let tab = observed(&mut owner);
            let notes = tab["agent"]["notes"].as_array()?;
            (tab["agent"]["state"] == "unknown" && notes.iter().any(|note| note == "hooks_pending"))
                .then_some(())
        });
        let at = (chrono::Utc::now() - chrono::TimeDelta::seconds(5)).to_rfc3339();
        let binding = json!({"client":"codex","id":codex_session,"bound_by":"launch",
            "bound_at":at,"verification":"verified","resumable":false});
        let tx = db.transaction().unwrap();
        assert_eq!(
            tx.execute(
                "UPDATE generations SET launch = json_set(launch,
                 '$.adapter.binding.session', json(?2), '$.adapter.leased_sessions', json(?3))
                 WHERE terminal_id = ?1 AND n = 1",
                rusqlite::params![
                    terminal.as_str(),
                    binding.to_string(),
                    json!([codex_session]).to_string()
                ],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            tx.execute(
                "UPDATE roles SET session = ?2 WHERE id = ?1",
                rusqlite::params![worker["role"]["id"].as_str(), binding.to_string()]
            )
            .unwrap(),
            1
        );
        tx.commit().unwrap();
    }
    let first = poll(|| {
        let tab = observed(&mut owner);
        (tab["agent"]["state"] == "waiting_input"
            && tab["agent"]["session"]["verification"] == "verified"
            && tab["agent"]["session"]["resumable"] == true)
            .then_some(tab)
    });
    if planned {
        owner.call(
            "account.update",
            json!({"account_id":claude,"overage":"none"}),
            None,
        );
        let now = chrono::Utc::now();
        let resets_at = (now + chrono::TimeDelta::hours(1)).to_rfc3339();
        let reading = json!({"source":"claude_statusline","read_at":now.to_rfc3339(),"verdict":"room",
            "windows":[{"name":"five_hour","used_percent":10,"reached":false,
                "window_minutes":300,"resets_at":resets_at}]});
        db.execute(
            "INSERT OR REPLACE INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![claude, reading.to_string(), now.timestamp_millis()],
        ).unwrap();
        let runtime = runtime();
        let stream = runtime
            .block_on(root.platform.ipc.connect(BOUND))
            .unwrap()
            .stream;
        let mut planner = Owner {
            stream,
            runtime,
            id: 0,
        };
        planner.send(&json!({"t":"hello","protocol":{"versions":[1]},
            "client":{"name":"ade-test","version":"1"},
            "features":["agents","accounts","usage","control","tasks","account_plan","pick"],
            "auth":{"scheme":"peer"}}));
        assert_eq!(planner.receive()["t"], "welcome");
        let saved = planner.call("account.plan.get", json!({"project_id":project}), None);
        planner.call(
            "account.plan.set",
            json!({"project_id":project,"revision":saved["revision"],"plan":{"auto_move":false,
                "allowed":[{"account_id":claude,"client":"claude_code","spend_cap":null,
                    "limit_share_percent":null,"five_hour_share_percent":null}],"overflow":[]}}),
            None,
        );
    }
    tab(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Check the example",
            "--kind",
            "research",
            "--key",
            "ALPHA-1",
        ],
        0,
    );
    let reply = tab(
        &root,
        "pm",
        &["task", "dispatch", "ALPHA-1", "--to", key, "--for", "work"],
        0,
    );
    let output = reply["stdout"].as_str().unwrap();
    assert!(
        output.contains(&format!(
            "Task assigned, but {key} will not read it on its own."
        )),
        "dispatch must warn when the assigned agent will not read its task: {reply}"
    );
    let printed = output
        .lines()
        .find_map(|line| line.strip_prefix("  ade "))
        .expect("dispatch must print the restart command");
    let parsed = result(
        Command::new("sh").args(["-c", &format!("printf '%s\\n' {printed}")]),
        0,
    );
    let text = String::from_utf8(parsed.stdout).unwrap();
    let words: Vec<_> = text.lines().collect();
    assert_eq!(words, ["role", "relaunch", key, "--resume"]);
    let before = tab_json(&root, "pm", &["task", "show", "ALPHA-1"], 0);
    let assignment = before["task"]["assignments"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    tab(&root, "pm", &words, 0);

    let brief = root.temp.path().join(format!("{key}.brief"));
    let prompt = poll(|| fs::read_to_string(&brief).ok());
    assert!(prompt.contains("ade mail inbox"), "{prompt}");
    let next = poll(|| {
        let next = observed(&mut owner);
        (next["generation"] == 2
            && next["state"] == "running"
            && (client == "codex" || next["agent"]["session"]["verification"] == "verified"))
            .then_some(next)
    });
    assert_eq!(
        next["agent"]["session"]["id"],
        first["agent"]["session"]["id"]
    );
    let after = tab_json(&root, "pm", &["task", "show", "ALPHA-1"], 0);
    let assignments = after["task"]["assignments"].as_array().unwrap();
    assert_eq!(
        assignments.len(),
        before["task"]["assignments"].as_array().unwrap().len()
    );
    assert_eq!(assignments.last().unwrap()["id"], assignment["id"]);
}

#[test]
fn fresh_claude_dispatch_tells_the_giver_to_inspect_the_agent() {
    if !delegated("task_commands::fresh_claude_dispatch_tells_the_giver_to_inspect_the_agent") {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, _) = prepare(&root, &mut owner);
    let worker = "dispatch-fresh";
    start_owner(&mut owner, &project, &account, "pm", "pm");
    let started = start_owner(&mut owner, &project, &account, worker, "worker");
    poll(|| {
        let tabs = owner.call("terminal.list", json!({"project_id":project}), None);
        let tab = tabs["terminals"]
            .as_array()?
            .iter()
            .find(|tab| tab["id"] == started["terminal"]["id"])?;
        (tab["agent"]["state"] == "waiting_input"
            && tab["agent"]["session"]["verification"] == "verified"
            && tab["agent"]["session"]["resumable"] == false
            && tab["agent"]["idle_confirmed_at"].is_null())
        .then_some(())
    });
    tab(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Check a fresh start",
            "--kind",
            "research",
            "--key",
            "ALPHA-1",
        ],
        0,
    );
    let reply = tab(
        &root,
        "pm",
        &[
            "task", "dispatch", "ALPHA-1", "--to", worker, "--for", "work",
        ],
        0,
    );
    let output = reply["stdout"].as_str().unwrap();
    assert!(
        output.contains("Task assigned, but dispatch-fresh will not read it on its own."),
        "the giver must hear at once that fresh Claude will not read the task: {reply}"
    );
    assert!(
        output.contains("Check the agent's tab before restarting."),
        "{reply}"
    );
    assert!(output.contains("ade role show dispatch-fresh"), "{reply}");
    assert!(!output.contains("--resume"), "{reply}");
}

#[test]
fn the_printed_claude_resume_starts_the_assignment_in_a_planned_project() {
    if delegated(
        "task_commands::the_printed_claude_resume_starts_the_assignment_in_a_planned_project",
    ) {
        printed_resume_delivers_the_existing_assignment("claude_code", true);
    }
}

#[test]
fn the_printed_codex_resume_starts_the_assignment() {
    if delegated("task_commands::the_printed_codex_resume_starts_the_assignment") {
        printed_resume_delivers_the_existing_assignment("codex", false);
    }
}

#[test]
fn an_idle_dispatch_reports_the_queue_before_the_worker_can_return() {
    if !delegated("task_commands::an_idle_dispatch_reports_the_queue_before_the_worker_can_return")
    {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    let worker = "dispatch-queued";
    start_owner(&mut owner, &project, &account, "pm", "pm");
    let started = start_owner(&mut owner, &project, &account, worker, "worker");
    let is_worker = |tab: &&Value| tab["id"] == started["terminal"]["id"];
    poll(|| {
        let tabs = owner.call("terminal.list", json!({"project_id":project}), None);
        let tab = tabs["terminals"].as_array()?.iter().find(is_worker)?;
        (tab["agent"]["state"] == "waiting_input"
            && tab["agent"]["idle_confirmed_at"].is_string()
            && tab["agent"]["session"]["resumable"] == true)
            .then_some(())
    });
    owner.call(
        "control.overage.set",
        json!({"project_id":project,"account_id":account,"allowed":false}),
        None,
    );
    tab(
        &root,
        "pm",
        &[
            "task",
            "create",
            "--title",
            "Queue proof",
            "--kind",
            "research",
            "--key",
            "ALPHA-1",
        ],
        0,
    );
    let id = Uuid::now_v7().to_string();
    let request = [
        "task", "dispatch", "ALPHA-1", "--to", worker, "--for", "work", "--op-id", &id,
    ];
    let queued = tab_json(&root, "pm", &request, 0);
    let operation = &queued["queued_dispatch"]["op_id"];
    assert_eq!(
        queued["queued_dispatch"]["state"], "queued",
        "idle dispatch must return a pending operation: {queued}"
    );
    assert!(operation.is_string(), "{queued}");
    assert!(queued.get("assignment_id").is_none(), "{queued}");
    let approval = pending(&mut owner, &project);
    let plain = tab(&root, "pm", &request, 0);
    let output = plain["stdout"].as_str().unwrap();
    assert!(
        output.contains("Queued ALPHA-1 for dispatch-queued"),
        "{plain}"
    );
    assert!(
        output.contains("the owner has to approve the start"),
        "{plain}"
    );

    let returned = [
        "--ready",
        "--summary",
        "Queue proof",
        "--report",
        brief.to_str().unwrap(),
        "--all-done",
    ];
    let mut without_key = vec!["task", "return"];
    without_key.extend(returned);
    let usage = tab(&root, worker, &without_key, 2);
    assert!(
        usage["stderr"]
            .as_str()
            .unwrap()
            .contains("Give a task key unless this role holds exactly one work or review task"),
        "{usage}"
    );
    let mut with_key = vec!["task", "return", "ALPHA-1"];
    with_key.extend(returned);
    let early = tab(&root, worker, &with_key, 1);
    assert!(
        early["stderr"]
            .as_str()
            .unwrap()
            .contains("ALPHA-1 is queued for this role. Return it after the assignment starts."),
        "{early}"
    );

    decision(&mut owner, &approval["id"], "approve");
    let detail = poll(|| {
        let detail = tab_json(&root, "pm", &["task", "show", "ALPHA-1"], 0);
        let queued = detail["task"]["queued_dispatches"]
            .as_array()?
            .iter()
            .find(|one| &one["op_id"] == operation)?;
        assert!(
            matches!(queued["state"].as_str(), Some("queued" | "admitted")),
            "{queued}"
        );
        (queued["state"] == "admitted").then(|| queued.clone())
    });
    assert!(detail["assignment_id"].is_string(), "{detail}");
    let prompt = poll(|| fs::read_to_string(root.temp.path().join("dispatch-queued.brief")).ok());
    assert!(prompt.contains("ALPHA-1"), "{prompt}");
    let done = tab_json(&root, worker, &without_key, 0);
    assert!(done["task"]["report_id"].is_string(), "{done}");
}
