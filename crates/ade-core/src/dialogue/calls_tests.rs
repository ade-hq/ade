use std::fs;

use serde_json::json;

use super::*;

const CLAUDE: &str = include_str!("../../tests/fixtures/claude/recorded-dialogue.jsonl");
const CODEX: &str = include_str!("../../tests/fixtures/codex/recorded-dialogue.jsonl");
const QWEN: &str = include_str!("../../tests/fixtures/qwen/session-tool.jsonl");
const ANTIGRAVITY: &str = include_str!("../../tests/fixtures/antigravity/events.jsonl");

fn place(client: AccountClient, text: &str) -> (tempfile::TempDir, Place) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("session.jsonl");
    fs::write(&path, text).unwrap();
    let place = Place {
        client,
        path,
        from: 0,
    };
    (folder, place)
}

/// The steps in one word each: a turn's mark, a command or another call, and a result.
fn words(steps: &[Step]) -> Vec<String> {
    steps
        .iter()
        .map(|step| match step {
            Step::Turn => "turn".into(),
            Step::Call(call) => {
                let kind = if call.command { "command" } else { "call" };
                format!("{kind} {}", call.id.as_deref().unwrap())
            }
            Step::Result(id) => format!("result {id}"),
        })
        .collect()
}

fn digest(tool: &str, input: Value) -> Option<Digest> {
    Call::new(&Value::Null, tool, input, 0).digest
}

#[test]
fn a_recorded_session_gives_its_turns_its_commands_and_their_results() {
    let turn = || "turn".to_owned();
    let ran = |id: &str| [format!("command {id}"), format!("result {id}")];
    let claude = [ran("toolu_msg_jk0j71bl"), ran("toolu_msg_o1edj0l0")];
    let codex = [ran("call_resp_z5j71x10"), ran("call_resp_qg4fqovh")];
    let [first, second] = claude.map(Vec::from);
    let claude = [vec![turn()], first, vec![turn()], second, vec![turn()]].concat();
    let [first, second] = codex.map(Vec::from);
    // Codex marks the end of each turn too, and the last one made no call.
    let (between, after) = (vec![turn(), turn()], vec![turn(), turn(), turn()]);
    let codex = [vec![turn()], first, between, second, after].concat();
    let qwen = [vec![turn()], ran("call_1").into()].concat();
    for (client, text, expected) in [
        (AccountClient::ClaudeCode, CLAUDE, claude),
        (AccountClient::Codex, CODEX, codex),
        (AccountClient::QwenCode, QWEN, qwen),
    ] {
        let (_folder, place) = place(client, text);
        let (steps, next, more) = read(&place).unwrap();
        assert_eq!(words(&steps), expected, "{client:?}");
        assert_eq!((next, more), (text.len() as u64, false), "{client:?}");
    }
}

#[test]
fn antigravity_reports_each_use_and_a_helpers_use_is_not_counted() {
    let report = |event: &str, payload: &Value| ReportArgs {
        terminal_id: "tab".into(),
        generation: 1,
        source: AdapterReportSource::AntigravityHook,
        event: Some(event.into()),
        payload: payload.as_object().unwrap().clone(),
        truncated: false,
        payload_bytes: 2,
        host: None,
    };
    let recorded: Vec<Value> = ANTIGRAVITY
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &Value| row["scenario"] == "tool_approval")
        .collect();
    let steps: Vec<_> = recorded
        .iter()
        .filter_map(|row| reported(&report(row["event"].as_str()?, &row["payload"]), 7))
        .collect();
    let id = "00000000-0000-4000-8000-000000000003";
    let ran = [format!("command {id}"), format!("result {id}")];
    assert_eq!(words(&steps)[..2], ran);
    assert_eq!(steps[2..], [Step::Turn]);

    let used = recorded.iter().find(|row| row["event"] == "PreToolUse");
    let mut helper = used.unwrap()["payload"].clone();
    helper["conversationId"] = json!("00000000-0000-4000-8000-000000000009");
    assert_eq!(reported(&report("PreToolUse", &helper), 7), None);
}

#[test]
fn a_call_is_the_same_whatever_its_caption_says_and_another_with_another_input() {
    for (tool, input, caption) in [
        ("Bash", json!({"command": "cat plan.md"}), "description"),
        ("run_shell_command", json!({"command": "ls"}), "description"),
        ("exec_command", json!({"cmd": "ls"}), "justification"),
        ("run_command", json!({"CommandLine": "ls"}), "toolSummary"),
        ("view_file", json!({"AbsolutePath": "/a"}), "toolSummary"),
    ] {
        let plain = digest(tool, input.clone());
        assert!(plain.is_some(), "{tool}");
        for words in ["Look at it", "Try once more"] {
            let mut input = input.clone();
            input[caption] = json!(words);
            assert_eq!(digest(tool, input), plain, "{tool}");
        }
        let mut other = input.clone();
        other["timeout"] = json!(5);
        assert_ne!(digest(tool, other), plain, "{tool}");
        assert_ne!(digest("Read", input), plain, "{tool}");
    }
    // The task of a helper is no caption.
    let agent = |task: &str| digest("Agent", json!({"description": task, "prompt": "Go"}));
    assert_ne!(agent("Read the plan"), agent("Write the plan"));
}

#[test]
fn a_call_that_only_waits_is_none_of_the_repeated() {
    for (tool, input) in [
        (
            "Bash",
            json!({"command": "ade event wait", "run_in_background": true}),
        ),
        ("run_shell_command", json!({"command": "ade event wait"})),
        ("run_command", json!({"CommandLine": "ade event wait"})),
        ("exec_command", json!({"cmd": "ade event wait"})),
        (
            "shell",
            json!({"command": ["bash", "-lc", "ade event wait"]}),
        ),
        (
            "write_stdin",
            json!({"session_id": 7, "yield_time_ms": 300_000}),
        ),
        ("write_stdin", json!({"session_id": 7, "chars": ""})),
        ("wait", json!({"cell_id": "3"})),
        ("wait_agent", json!({"timeout_ms": 60_000})),
        ("sleep", json!({"duration_ms": 600_000})),
    ] {
        let call = Call::new(&json!("one"), tool, input.clone(), 0);
        assert_eq!((call.digest, call.command), (None, false), "{tool} {input}");
    }
    for (tool, input) in [
        ("Bash", json!({"command": "ade event wait && npm test"})),
        ("Bash", json!({"command": "ade task show SHOP-1"})),
        ("write_stdin", json!({"session_id": 7, "chars": "y\n"})),
    ] {
        assert!(digest(tool, input.clone()).is_some(), "{tool} {input}");
    }
}

#[test]
fn a_record_is_read_on_by_whole_lines_and_nothing_is_read_twice() {
    let line = |id: &str| {
        let call = json!({"type": "tool_use", "id": id, "name": "Read", "input": {}});
        json!({"type": "assistant", "message": {"content": [call]}}).to_string() + "\n"
    };
    let (one, two) = (line("one"), line("two"));
    let half = one.clone() + &two[..20];
    let (_folder, mut place) = place(AccountClient::ClaudeCode, &half);
    let (steps, next, more) = read(&place).unwrap();
    assert_eq!(words(&steps), ["call one"]);
    assert_eq!((next, more), (one.len() as u64, false));

    place.from = next;
    fs::write(&place.path, one.clone() + &two).unwrap();
    let (steps, next, _) = read(&place).unwrap();
    assert_eq!(words(&steps), ["call two"]);

    // The client writes the file anew: what is there for a moment was read before.
    place.from = next;
    fs::write(&place.path, &one).unwrap();
    assert_eq!(read(&place).unwrap(), (Vec::new(), next, false));
}

/// What a client writes for its helpers, by itself, and as the summary of a long turn.
#[test]
fn a_line_that_is_not_the_agents_own_ends_no_turn_and_makes_no_call() {
    let call = json!([{"type": "tool_use", "id": "one", "name": "Read", "input": {}}]);
    let mut text = String::new();
    for (kind, mark, content) in [
        ("assistant", "isSidechain", call),
        ("user", "isMeta", json!("The hook says")),
        ("user", "isCompactSummary", json!("So far")),
    ] {
        let mut row = json!({"type": kind, "message": {"content": content}});
        row[mark] = json!(true);
        text += &format!("{row}\n");
    }
    let (_folder, place) = place(AccountClient::ClaudeCode, &text);
    assert!(read(&place).unwrap().0.is_empty());
}

#[test]
fn a_new_session_is_read_from_its_beginning_and_a_resumed_one_from_where_it_was() {
    use crate::{claude::Generation, dialogue::Watch, wire::agents::AdapterSessionMode};

    let folder = tempfile::tempdir().unwrap();
    let id = "10000000-0000-4000-8000-000000000001";
    let path = folder.path().join(format!("sessions/rollout-{id}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let meta = json!({"type": "session_meta", "payload": {"id": id}}).to_string() + "\n";
    fs::write(&path, &meta).unwrap();
    let old = meta.len() as u64;
    for (session_mode, begins) in [
        (AdapterSessionMode::New, 0),
        (AdapterSessionMode::Resume, old),
    ] {
        let binding = serde_json::from_value(json!({
            "role_id": id, "client": "codex", "session_mode": session_mode, "model": null,
            "effort": null, "state": "running", "state_since": "2026-12-10T10:00:00.000Z",
            "session": {"client": "codex", "id": id, "bound_by": "launch",
                "verification": "verified", "resumable": false, "bound_at": null},
            "limit": null, "last_error": null, "usage": null, "notes": []}));
        let state = Generation::new_unbound(binding.unwrap(), 1, folder.path().into());
        let mut watch = Watch::default();
        assert_eq!(watch.unread(), None);
        assert_eq!(watch.grown(&state, 0), Some(old));
        let first = watch.unread().unwrap();
        assert_eq!((first.client, first.from), (AccountClient::Codex, begins));
        watch.read(&first, old, false);
        assert_eq!(watch.unread(), None, "nothing new");

        fs::write(&path, meta.repeat(2)).unwrap();
        assert_eq!(watch.grown(&state, 250), Some(2 * old));
        let next = watch.unread().unwrap();
        assert_eq!(next.from, old);
        // What was read is another place, so this one stays unread.
        let other = Place { from: 1, ..first };
        watch.read(&other, 0, false);
        assert_eq!(watch.unread(), Some(next));
        fs::write(&path, &meta).unwrap();
    }
}
