use super::*;
use serde_json::json;

fn home(path: PathBuf) -> Home {
    Home {
        root: path,
        accounts: Vec::new(),
        shared: false,
    }
}

fn put(path: &Path, content: &str, at: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + at))
        .unwrap();
}

#[test]
fn claude_folder_and_recorded_cwd_must_both_match_on_each_platform() {
    for (cwd, folder) in [
        ("/home/user/my_repo", "-home-user-my-repo"),
        ("/Users/user/My Repo", "-Users-user-My-Repo"),
        (r"C:\Users\user\My Repo", "C--Users-user-My-Repo"),
        (r"\\?\C:\Users\user\My Repo", "C--Users-user-My-Repo"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let homes = [
            home(temp.path().join(".claude")),
            home(temp.path().join("managed")),
        ];
        let paths = [PathBuf::from(cwd)];
        let mut expected = Vec::new();
        for at in 0..24 {
            let id = Uuid::now_v7().to_string();
            let record = json!({"type":"user","sessionId":id,"cwd":cwd,
                "message":{"content":[{"type":"text","text":"  First line  \nprivate"}]}});
            put(
                &homes[at % 2]
                    .root
                    .join("projects")
                    .join(folder)
                    .join(format!("{id}.jsonl")),
                &record.to_string(),
                at as u64,
            );
            expected.push(id);
        }
        let dir = homes[0].root.join("projects").join(folder);
        put(&dir.join(format!("{}.jsonl", Uuid::now_v7())), "{", 26);
        let wrong = Uuid::now_v7().to_string();
        put(
            &dir.join(format!("{wrong}.jsonl")),
            &json!({"type":"user","cwd":"/elsewhere","sessionId":wrong}).to_string(),
            25,
        );
        let rows = recent(AccountClient::ClaudeCode, &homes, &paths);
        assert_eq!(rows.len(), 20);
        assert!(rows.iter().all(|row| row.title == "First line"));
        assert!(
            rows.iter()
                .map(|row| &row.id)
                .eq(expected.iter().rev().take(20))
        );
    }
}

#[test]
fn codex_uses_rollout_metadata_across_accounts_and_worktrees() {
    let temp = tempfile::tempdir().unwrap();
    let homes = [
        home(temp.path().join(".codex")),
        home(temp.path().join("managed")),
    ];
    let paths = [
        PathBuf::from("/home/user/project"),
        PathBuf::from("/home/user/.worktrees/project/task"),
    ];
    for (index, cwd) in paths.iter().enumerate() {
        let id = Uuid::now_v7();
        let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}});
        let tool = json!({"type":"response_item","payload":{"type":"function_call_output","output":"internal"}});
        let prompt =
            json!({"type":"event_msg","payload":{"type":"user_message","message":"a".repeat(155)}});
        put(
            &homes[index]
                .root
                .join(format!("sessions/2026/01/02/rollout-{id}.jsonl")),
            &format!("{meta}\n{tool}\n{prompt}\n"),
            index as u64,
        );
    }
    put(
        &homes[1].root.join("sessions/rollout-broken.jsonl"),
        "not json",
        4,
    );
    let rows = recent(AccountClient::Codex, &homes, &paths);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].cwd, paths[1]);
    assert_eq!(rows[0].home, 1);
    assert_eq!(rows[1].home, 0);
    assert_eq!(rows[0].title, "a".repeat(120));
}

#[test]
fn qwen_requires_the_chat_cwd_and_skips_non_owner_messages() {
    let temp = tempfile::tempdir().unwrap();
    let homes = [home(temp.path().join("runtime"))];
    let id = Uuid::now_v7();
    let cwd = "/Users/user/project";
    let cron = json!({"type":"user","sessionId":id,"cwd":cwd,"subtype":"cron","message":{"parts":[{"text":"automation"}]}});
    let prompt =
        json!({"type":"user","sessionId":id,"cwd":cwd,"message":{"parts":[{"text":"Start here"}]}});
    put(
        &homes[0]
            .root
            .join(format!("projects/project/chats/{id}.jsonl")),
        &format!("{cron}\n{prompt}\n"),
        1,
    );
    assert!(recent(AccountClient::QwenCode, &homes, &[PathBuf::from("/other")]).is_empty());
    assert_eq!(
        recent(AccountClient::QwenCode, &homes, &[PathBuf::from(cwd)])[0].title,
        "Start here"
    );
}

#[test]
fn large_first_user_rows_preserve_the_next_identity_and_prompt() {
    let temp = tempfile::tempdir().unwrap();
    let homes = [home(temp.path().to_owned())];
    let cwd = "/work/project";
    let paths = [PathBuf::from(cwd)];
    let id = Uuid::now_v7();
    let image = "a".repeat(3 * LINE_BYTES);
    let large = json!({"type":"user","cwd":cwd,"sessionId":id,
        "message":{"content":[{"type":"image","source":{"data":image}}]}});
    let reply = json!({"type":"assistant","cwd":cwd,"sessionId":id});
    let file = homes[0]
        .root
        .join(format!("projects/-work-project/{id}.jsonl"));
    put(&file, &format!("{large}\n{reply}\n"), 1);
    let rows = recent(AccountClient::ClaudeCode, &homes, &paths);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id.to_string());
    assert!(rows[0].title.is_empty());

    let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}});
    let large = json!({"type":"response_item","payload":{"role":"user","type":"message",
        "content":[{"type":"input_image","image_url":image}]}});
    let prompt = json!({"type":"event_msg","payload":{"type":"user_message","message":" \n\n  Inspect screenshot  \nsecond line"}});
    let file = homes[0].root.join(format!("sessions/rollout-{id}.jsonl"));
    put(&file, &format!("{meta}\n{large}\n{prompt}\n"), 1);
    let rows = recent(AccountClient::Codex, &homes, &paths);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id.to_string());
    assert_eq!(rows[0].title, "Inspect screenshot");
}

#[test]
fn a_record_cut_by_the_file_budget_is_not_a_malformed_record() {
    let temp = tempfile::tempdir().unwrap();
    let homes = [home(temp.path().to_owned())];
    let cwd = "/work/project";
    let paths = [PathBuf::from(cwd)];
    let id = Uuid::now_v7();
    let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}});
    let file = homes[0].root.join(format!("sessions/rollout-{id}.jsonl"));
    let mut content = format!("{meta}\n");
    let skip = format!("{}\n", json!({"padding":"x".repeat(LINE_BYTES)}));
    while content.len() + skip.len() < FILE_BYTES as usize {
        content.push_str(&skip);
    }
    content.push_str(&" ".repeat(FILE_BYTES as usize - content.len() - 10));
    content.push_str("{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"outside\"}}\n");
    put(&file, &content, 1);
    let rows = recent(AccountClient::Codex, &homes, &paths);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].title.is_empty());
    put(&file, &format!("{meta}\nmalformed\n"), 2);
    assert!(recent(AccountClient::Codex, &homes, &paths).is_empty());
}

#[test]
fn newest_claude_copy_wins_across_homes() {
    let temp = tempfile::tempdir().unwrap();
    let homes = [
        home(temp.path().join("destination")),
        home(temp.path().join("source")),
    ];
    let cwd = "/work/project";
    let id = Uuid::now_v7();
    let file = format!("projects/-work-project/{id}.jsonl");
    let row = json!({"type":"user","sessionId":id,"cwd":cwd,"message":{"content":"\n  First line  \nSecond"}});
    for (index, home) in homes.iter().enumerate() {
        put(&home.root.join(&file), &row.to_string(), 2 - index as u64);
    }
    let rows = recent(AccountClient::ClaudeCode, &homes, &[PathBuf::from(cwd)]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].home, 0);
    assert_eq!(rows[0].title, "First line");
}

#[test]
fn codex_candidate_budget_is_per_home_and_precedes_project_filtering() {
    let temp = tempfile::tempdir().unwrap();
    let homes = [
        home(temp.path().join("busy")),
        home(temp.path().join("quiet")),
    ];
    let cwd = "/work/project";
    let rollout = |index: usize, at: u64, path: &str| {
        let id = Uuid::now_v7();
        let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":path}});
        put(
            &homes[index]
                .root
                .join(format!("sessions/rollout-{id}.jsonl")),
            &meta.to_string(),
            at,
        );
    };
    rollout(0, 0, cwd);
    rollout(1, 0, cwd);
    for at in 1..=CANDIDATES_PER_HOME {
        rollout(0, at as u64, "/work/other");
    }
    let rows = recent(AccountClient::Codex, &homes, &[PathBuf::from(cwd)]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].home, 1);
}
