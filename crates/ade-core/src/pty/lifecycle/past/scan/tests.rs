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
