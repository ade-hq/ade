use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ade_core::{
    claude::{
        Confirmation, Generation, LaunchAccount, LaunchPlan, LaunchRequest, SessionStartEvidence,
        StartSource,
    },
    dialogue,
    git::GitRunner,
    handover::{Build, MissingSources, Pack},
    store::{HandoverSide, UnitKind},
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::{
            AccountClient, AdapterAgentMode, AdapterHandoverPart, AdapterHandoverTaskSource,
            AdapterRole, AdapterRoleState, AdapterVerification, DialogueItem, DialogueReadArgs,
            DialogueRole, DialogueState, DialogueUnavailable,
        },
    },
};
use ade_platform::{
    Environment,
    fake::{self, FakeConfig},
};
use serde_json::{Value, json};
use uuid::Uuid;

const QWEN_TOOL: &str = include_str!("fixtures/qwen/session-tool.jsonl");
const QWEN_QUOTA: &str = include_str!("fixtures/qwen/session-quota.jsonl");
const QWEN_RESUMED: &str = include_str!("fixtures/qwen/session-plain-resumed.jsonl");
const AGY_TOOL: &str = include_str!("fixtures/antigravity/transcripts/tool_approval.jsonl");
const AGY_THINKING: &str = include_str!("fixtures/antigravity/transcripts/thinking.jsonl");
const STAMP: &str = "2026-12-12T00:00:00.000Z";

fn session(client: AccountClient, root: &Path, recording: &str) -> (Generation, PathBuf) {
    let id = Uuid::now_v7().to_string();
    let qwen = client == AccountClient::QwenCode;
    let home = root.join("home");
    let account = LaunchAccount {
        account_id: "fixture".into(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::ApiKey,
        program: PathBuf::from(if qwen { "qwen" } else { "agy" }),
        home: qwen.then(|| home.join(".qwen")),
        client_version: Some(if qwen { "0.29.9" } else { "1.5.32" }.into()),
    };
    let request = LaunchRequest {
        terminal_id: "fixture-tab",
        role_id: "fixture-role",
        generation: 1,
        cwd: root,
        owner_home: &home,
        account: &account,
        resume: None,
        model: None,
        effort: None,
        prompt: None,
        title: "Fixture",
        forwarder: Path::new("ade-core"),
        generation_dir: &root.join("generation"),
    };
    let (plan, transcript, reported) = if qwen {
        let mut env = Environment::default();
        let runtime = root.join("runtime");
        env.set("QWEN_RUNTIME_DIR", runtime.as_os_str());
        let transcript = runtime.join(format!("projects/fixture/chats/{id}.jsonl"));
        (
            LaunchPlan::build_qwen(request, env, 0),
            transcript.clone(),
            transcript,
        )
    } else {
        let logs = home.join(format!(
            ".gemini/antigravity-cli/brain/{id}/.system_generated/logs"
        ));
        (
            LaunchPlan::build_antigravity(request, Environment::default(), 0),
            logs.join("transcript.jsonl"),
            logs.join("transcript_full.jsonl"),
        )
    };
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, recording).unwrap();
    let mut generation = plan.unwrap().generation;
    generation.binding.session.id = Some(id.clone());
    generation.binding.session.verification = AdapterVerification::Verified;
    generation.confirmation = Some(Confirmation::Confirmed(SessionStartEvidence {
        generation: 1,
        source: StartSource::Startup,
        session_id: id,
        transcript_path: Some(reported),
    }));
    (generation, transcript)
}

fn args() -> DialogueReadArgs {
    DialogueReadArgs {
        terminal_id: "fixture-tab".into(),
        before: None,
        after: None,
        limit: None,
    }
}

fn items(generation: &Generation) -> Vec<DialogueItem> {
    let result = dialogue::read(generation, &args()).ok().unwrap();
    assert_eq!(result.state, DialogueState::Available);
    result.items.unwrap()
}

#[test]
fn recorded_tool_turns_show_user_answer_call_and_matching_result() {
    for (client, recording, first, answer, tool, argument) in [
        (
            AccountClient::QwenCode,
            QWEN_TOOL,
            "run it SCN_TOOL",
            "The command ran.",
            "run_shell_command",
            "touch ade-fixture.txt",
        ),
        (
            AccountClient::Antigravity,
            AGY_TOOL,
            "run it",
            "Done.",
            "run_command",
            "echo hello > out.txt",
        ),
    ] {
        let temporary = tempfile::tempdir().unwrap();
        let (mut generation, transcript) = session(client, temporary.path(), recording);
        let items = items(&generation);
        assert!(matches!(items.as_slice(), [
            DialogueItem::Message { role: DialogueRole::User, text, offset: 0, at: Some(_), .. },
            DialogueItem::ToolCall { name, summary, call_id, .. },
            DialogueItem::ToolResult { call_id: result_id, is_error: false, .. },
            DialogueItem::Message { role: DialogueRole::Assistant, text: reply, .. },
        ] if text == first && reply == answer && name == tool && summary == argument && call_id == result_id));

        generation.binding.session.verification = AdapterVerification::Unverified;
        let result = dialogue::read(&generation, &args()).ok().unwrap();
        assert_eq!(result.reason, Some(DialogueUnavailable::SessionUnverified));
        assert!(result.items.is_none());
        generation.binding.session.verification = AdapterVerification::Verified;
        fs::remove_file(transcript).unwrap();
        let result = dialogue::read(&generation, &args()).ok().unwrap();
        assert_eq!(result.reason, Some(DialogueUnavailable::FileMissing));
    }
}

#[test]
fn recorded_qwen_quota_and_resume_read_in_file_order() {
    let temporary = tempfile::tempdir().unwrap();
    let (generation, transcript) = session(AccountClient::QwenCode, temporary.path(), QWEN_QUOTA);
    assert!(
        matches!(items(&generation).as_slice(), [DialogueItem::Message { role: DialogueRole::User, .. }, DialogueItem::Error { text, .. }] if text == "402 quota exhausted")
    );
    fs::write(transcript, format!("{QWEN_RESUMED}{{\"type\":\"user\"}}")).unwrap();
    let first = dialogue::read(
        &generation,
        &DialogueReadArgs {
            after: Some(0),
            limit: Some(2),
            ..args()
        },
    )
    .ok()
    .unwrap();
    assert_eq!(first.more, Some(true));
    assert!(
        matches!(first.items.unwrap().as_slice(), [DialogueItem::Message { role: DialogueRole::User, text, .. }, DialogueItem::Message { role: DialogueRole::Assistant, .. }] if text == "hello SCN_PLAIN")
    );
    let next = dialogue::read(
        &generation,
        &DialogueReadArgs {
            after: first.end,
            ..args()
        },
    )
    .ok()
    .unwrap();
    assert_eq!(next.end, Some(QWEN_RESUMED.len() as u64));
    assert!(
        matches!(next.items.unwrap().as_slice(), [DialogueItem::Message { role: DialogueRole::User, text, .. }, DialogueItem::Message { role: DialogueRole::Assistant, .. }] if text == "again SCN_PLAIN")
    );
}

#[test]
fn antigravity_ignores_injected_context_and_shows_errors() {
    let temporary = tempfile::tempdir().unwrap();
    // Format-derived cases for the error rows and content that never becomes dialogue.
    let extra = concat!(
        "{\"type\":\"USER_INPUT\",\"source\":\"USER_IMPLICIT\",\"content\":\"injected\"}\n",
        "{\"type\":\"PLANNER_RESPONSE\",\"thinking\":\"hidden\"}\n",
        "{\"type\":\"GENERIC\",\"source\":\"MODEL\",\"status\":\"ERROR\",\"step_index\":5,\"error\":\"permission denied\"}\n",
        "{\"type\":\"ERROR_MESSAGE\",\"error\":\"request rejected\"}\n",
    );
    let (generation, _) = session(
        AccountClient::Antigravity,
        temporary.path(),
        &format!("{AGY_THINKING}{extra}"),
    );
    assert!(matches!(items(&generation).as_slice(), [
        DialogueItem::Message { role: DialogueRole::User, text, .. },
        DialogueItem::Message { role: DialogueRole::Assistant, .. },
        DialogueItem::ToolResult { text: failure, is_error: true, .. },
        DialogueItem::Error { text: error, .. },
    ] if text == "think" && failure == "permission denied" && error == "request rejected"));
}

#[test]
fn both_pack_sources_filter_before_reader_cuts() {
    for (client, recording) in [
        (AccountClient::QwenCode, QWEN_TOOL),
        (AccountClient::Antigravity, AGY_TOOL),
    ] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let first_line = recording.lines().next().unwrap();
        let mut first: Value = serde_json::from_str(first_line).unwrap();
        // An invented value starts close enough to each reader cap that cutting first would
        // leave a prefix of it in the pack. Construct it at runtime for the history scanner.
        let dummy = "x".repeat(64);
        let prompt = format!("task password={dummy}");
        let reply = format!("{} Bearer {dummy} after", "a".repeat(7_980));
        let tool_arg = format!("{} Bearer {dummy}", "a".repeat(148));
        let request_wrapped = format!(
            "<USER_REQUEST>\n{prompt}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>injected</ADDITIONAL_METADATA>"
        );
        let qwen = client == AccountClient::QwenCode;
        let mut rows = Vec::new();
        if qwen {
            first["message"]["parts"][0]["text"] = json!(prompt);
            rows.push(first);
            rows.push(json!({"type":"assistant","message":{"parts":[{"text":reply},{"functionCall":{"id":"fixture","name":"tool","args":{"command":tool_arg}}}]}}));
        } else {
            first["content"] = json!(request_wrapped);
            rows.push(first);
            rows.push(json!({"type":"PLANNER_RESPONSE","step_index":1,"content":reply,"tool_calls":[{"name":"tool","args":{"CommandLine":tool_arg}}]}));
        }
        let text = rows
            .iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>();
        let (generation, _) = session(client, root, &text);
        let pack = build_pack(root, &generation);
        assert!(pack.parts.iter().any(|part| matches!(part, AdapterHandoverPart::Task(task) if task.source == Some(AdapterHandoverTaskSource::FirstMessage))));
        let files = pack.files();
        let task = &files
            .iter()
            .find(|file| file.name == "task.md")
            .unwrap()
            .text;
        assert_eq!(task, "task password=[secret removed by adehq]");
        let excerpt = &files
            .iter()
            .find(|file| file.name == "transcript.md")
            .unwrap()
            .text;
        assert!(excerpt.contains("User: task password=[secret removed by adehq]"));
        assert!(excerpt.contains("Agent: aaaa"));
        assert!(
            excerpt.lines().any(|line| line.starts_with("Tool: tool ")
                && line.ends_with("[secret removed by adehq]"))
        );
        assert!(!excerpt.contains("xxxx"));
    }
}

#[test]
fn antigravity_vendor_cuts_keep_fragments_out_of_the_pack_and_results_unpaired() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    // A format-derived cut through a dummy private key, before its closing delimiter.
    let prefix = format!("-----BEGIN {}-----\nclient-cut-dummy", "PRIVATE KEY");
    let rows = [
        json!({"type":"USER_INPUT","source":"USER_EXPLICIT","content":"Please continue."}),
        json!({"type":"PLANNER_RESPONSE","step_index":1,"content":"Visible answer.",
            "thinking":"hidden reasoning fragment","truncated_fields":["thinking"]}),
        json!({"type":"PLANNER_RESPONSE","step_index":2,"content":prefix,
            "truncated_fields":["content"]}),
        json!({"type":"PLANNER_RESPONSE","step_index":3,"tool_calls":[
            {"name":"partial_call","args":{"CommandLine":prefix}}],"truncated_fields":["tool_calls"]}),
        json!({"type":"GENERIC","source":"MODEL","step_index":4,"status":"ERROR",
            "content":prefix,"truncated_fields":["content"]}),
        json!({"type":"ERROR_MESSAGE","error":prefix,"truncated_fields":["error"]}),
    ];
    let recording = rows
        .iter()
        .map(|row| format!("{row}\n"))
        .collect::<String>();
    let (generation, _) = session(AccountClient::Antigravity, root, &recording);
    const CUT: &str = "[text cut by the client]";
    assert!(matches!(items(&generation).as_slice(), [
        DialogueItem::Message { role: DialogueRole::User, .. },
        DialogueItem::Message { text: answer, truncated: false, .. },
        DialogueItem::Message { text: cut, truncated: true, .. },
        DialogueItem::Message { text: calls, .. },
        DialogueItem::ToolResult { text: result, call_id, truncated: true, is_error: true, .. },
        DialogueItem::Error { text: error, .. },
    ] if answer == "Visible answer." && cut == &prefix && calls == CUT && result == &prefix && call_id == "4"
        && error.starts_with(CUT) && error.ends_with(&prefix)));

    let pack = build_pack(root, &generation);
    let files = pack.files();
    let excerpt = &files
        .iter()
        .find(|file| file.name == "transcript.md")
        .unwrap()
        .text;
    assert_eq!(
        excerpt,
        concat!(
            "User: Please continue.\n",
            "Agent: Visible answer.\n",
            "Agent: [text cut by the client]\n",
            "Agent: [text cut by the client]\n",
            "Failed tool result: [text cut by the client]\n",
            "Error: [text cut by the client]\n",
        )
    );
    assert!(
        files
            .iter()
            .all(|file| !file.text.contains("client-cut-dummy"))
    );
}

fn build_pack(root: &Path, generation: &Generation) -> Pack {
    let client = generation.binding.client;
    let (platform, _) = fake::platform(FakeConfig::new(root.join("platform"))).unwrap();
    let runner = GitRunner::new(Arc::new(platform), Arc::new(Mutex::new(UnitKind::Unknown)));
    let role = AdapterRole {
        refused_starts: Vec::new(),
        legacy_title: None,
        local: None,
        sandbox: None,
        sandbox_by: None,
        profile: None,
        id: "fixture-role".into(),
        project_id: "fixture-project".into(),
        key: "worker".into(),
        title: "Fixture".into(),
        client,
        model: None,
        effort: None,
        worktree_id: None,
        terminal_id: None,
        session: None,
        history: Vec::new(),
        state: AdapterRoleState::WaitingInput,
        usage: None,
        created_at: STAMP.into(),
        updated_at: STAMP.into(),
        removed_at: None,
        standing: None,
        first_prompt_set: None,
        handover: None,
        control: None,
        recovery: None,
        unread_mail: false,
        unread_mail_count: None,
    };
    let from = HandoverSide {
        local: None,
        client,
        model: None,
        effort: None,
        account_id: None,
        session_id: generation.binding.session.id.clone(),
    };
    let to = HandoverSide {
        client: AccountClient::ClaudeCode,
        session_id: None,
        ..from.clone()
    };
    Build {
        id: Uuid::now_v7(),
        at: STAMP,
        role: &role,
        mode: AdapterAgentMode::Team,
        project_name: "Fixture",
        root,
        home: root,
        default_branch: None,
        from: &from,
        to: &to,
        from_label: None,
        to_label: None,
        from_version: None,
        to_version: None,
        owner_note: None,
        note: None,
        role_brief: None,
        previous_task: None,
        generation: Some(generation),
        interrupted: false,
        runner: &runner,
        deadline: Instant::now() + Duration::from_secs(10),
        tasks: &MissingSources,
        messages: &MissingSources,
    }
    .pack()
}
