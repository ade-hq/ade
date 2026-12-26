use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::json;

use super::{ReadError, Source, Watch, claude::Claude, codex::Codex, page, read};
use crate::{
    claude::{Confirmation, Generation, SessionStartEvidence, StartSource},
    homes::{codex_hooks, fs::StdFs},
    wire::agents::{
        AccountClient, AdapterBinding, AdapterBoundBy, AdapterReportSource, AdapterSession,
        AdapterSessionMode, AdapterState, AdapterVerification, CodexHookSetupState, DialogueItem,
        DialogueNotice, DialogueReadArgs, DialogueRole, DialogueState, DialogueUnavailable,
        ReportArgs,
    },
};

const CLAUDE: &str = include_str!("../../tests/fixtures/claude/dialogue.jsonl");
const CODEX: &str = include_str!("../../tests/fixtures/codex/dialogue.jsonl");
// Recorded from the installed CLIs (Claude Code 2.1.345, Codex 0.177.0) against a
// local fake model server: a turn with a tool call, one with a failed call, and one
// the API refused. See the README beside each file.
const CLAUDE_RECORDED: &str = include_str!("../../tests/fixtures/claude/recorded-dialogue.jsonl");
const CODEX_RECORDED: &str = include_str!("../../tests/fixtures/codex/recorded-dialogue.jsonl");
// What the readers make of the recordings, as the wire carries it. The browser spec
// serves the same files, so the screen and the core are held to one answer.
const CLAUDE_RECORDED_ITEMS: &str =
    include_str!("../../tests/fixtures/claude/recorded-dialogue.items.json");
const CODEX_RECORDED_ITEMS: &str =
    include_str!("../../tests/fixtures/codex/recorded-dialogue.items.json");

fn decode_all(source: &dyn Source, text: &str) -> Vec<DialogueItem> {
    let mut offset = 0;
    let mut items = Vec::new();
    for line in text.split_inclusive('\n') {
        items.extend(source.decode(line.as_bytes(), offset));
        offset += line.len() as u64;
    }
    items
}

fn generation(
    client: AccountClient,
    verification: AdapterVerification,
    id: Option<&str>,
    home: &Path,
) -> Generation {
    let session = AdapterSession {
        client,
        id: id.map(str::to_owned),
        bound_by: id.map(|_| AdapterBoundBy::Launch),
        verification,
        resumable: false,
        bound_at: None,
    };
    let binding = AdapterBinding {
        role_id: "01a254bc-f780-7009-8009-5eed00000009".into(),
        client,
        session_mode: AdapterSessionMode::New,
        model: None,
        effort: None,
        session,
        state: AdapterState::Running,
        state_since: "2026-12-10T10:00:00.000Z".into(),
        idle_confirmed_at: None,
        limit: None,
        last_error: None,
        usage: None,
        notes: Vec::new(),
        gate_stop: None,
        profile: None,
    };
    Generation::new_unbound(binding, 1, home.into())
}

fn args(terminal: &str) -> DialogueReadArgs {
    DialogueReadArgs {
        terminal_id: terminal.into(),
        before: None,
        after: None,
        limit: None,
    }
}

fn text_of(item: &DialogueItem) -> &str {
    match item {
        DialogueItem::Message { text, .. }
        | DialogueItem::ToolResult { text, .. }
        | DialogueItem::Error { text, .. }
        | DialogueItem::Compaction { text, .. } => text,
        DialogueItem::ToolCall { summary, .. } => summary,
        DialogueItem::Notice { .. } => panic!("a note has no text"),
    }
}

#[test]
fn a_user_message_names_the_sender_its_record_belongs_to() {
    use crate::wire::agents::DialogueSender;
    let lead = DialogueSender::Role {
        title: "Lead".into(),
    };
    let senders = super::Senders::from([("sent-by-lead".to_owned(), lead.clone())]);
    let options = super::ReadOptions {
        senders: Some(&senders),
        ..Default::default()
    };
    for (id, expected) in [("sent-by-lead", Some(lead)), ("typed-by-the-person", None)] {
        let line = json!({"type":"user","uuid":id,"message":{"role":"user","content":"Go on"}});
        let items = Claude.decode_with(line.to_string().as_bytes(), 0, options);
        let [DialogueItem::Message { from, .. }] = items.as_slice() else {
            panic!("one message");
        };
        assert_eq!(*from, expected);
    }
}

#[test]
fn a_recorded_claude_transcript_renders_turns_tool_calls_and_errors() {
    let items = decode_all(&Claude, CLAUDE);
    let kinds: Vec<&str> = items
        .iter()
        .map(|item| match item {
            DialogueItem::Message {
                role: DialogueRole::User,
                ..
            } => "user",
            DialogueItem::Message { .. } => "assistant",
            DialogueItem::ToolCall { .. } => "call",
            DialogueItem::ToolResult { is_error: true, .. } => "failed",
            DialogueItem::ToolResult { .. } => "result",
            DialogueItem::Error { .. } => "error",
            DialogueItem::Compaction { .. } => "compaction",
            DialogueItem::Notice { .. } => panic!("the transcript holds no note of the client"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "user",
            "assistant",
            "call",
            "result",
            "call",
            "failed",
            "error",
            "error",
            "user",
            "call",
            "assistant",
            "result"
        ]
    );
    assert_eq!(
        text_of(&items[0]),
        "Run the tests and fix the first failure."
    );
    assert_eq!(text_of(&items[2]), "npm test -- --run");
    assert_eq!(text_of(&items[4]), "/fixture/project/src/date.ts");
    assert_eq!(text_of(&items[5]), "File does not exist.");
    assert_eq!(text_of(&items[6]), "API Error: 529 overloaded_error");
    assert_eq!(text_of(&items[7]), "API Error: Request was aborted.");
    assert_eq!(text_of(&items[9]), "/fixture/project/src/dates.ts");
    match &items[11] {
        DialogueItem::ToolResult {
            text, truncated, ..
        } => {
            assert_eq!(text.chars().count(), 2_000);
            assert!(truncated);
        }
        other => panic!("expected a tool result, got {other:?}"),
    }
    // One line, two items: their order is the index.
    let indexes: Vec<(u64, u32)> = items[9..11]
        .iter()
        .map(|item| match item {
            DialogueItem::ToolCall { offset, n, .. } | DialogueItem::Message { offset, n, .. } => {
                (*offset, *n)
            }
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(indexes[0].0, indexes[1].0);
    assert_eq!((indexes[0].1, indexes[1].1), (0, 1));
    match &items[0] {
        DialogueItem::Message { at, .. } => {
            assert_eq!(at.as_deref(), Some("2026-12-10T10:00:00.000Z"));
        }
        other => panic!("expected a message, got {other:?}"),
    }
}

#[test]
fn a_recorded_codex_rollout_renders_turns_tool_calls_and_errors() {
    let items = decode_all(&Codex, CODEX);
    let kinds: Vec<&str> = items
        .iter()
        .map(|item| match item {
            DialogueItem::Message {
                role: DialogueRole::User,
                ..
            } => "user",
            DialogueItem::Message { .. } => "assistant",
            DialogueItem::ToolCall { .. } => "call",
            DialogueItem::ToolResult { is_error: true, .. } => "failed",
            DialogueItem::ToolResult { .. } => "result",
            DialogueItem::Error { .. } => "error",
            DialogueItem::Compaction { .. } => "compaction",
            DialogueItem::Notice { .. } => panic!("the rollout holds no note of the client"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "user",
            "call",
            "result",
            "call",
            "result",
            "call",
            "failed",
            "assistant",
            "error",
            "error",
            "error"
        ]
    );
    assert_eq!(text_of(&items[0]), "Add a retry to the fetch helper.");
    assert_eq!(text_of(&items[1]), "bash -lc rg fetch src");
    assert_eq!(
        text_of(&items[2]),
        "src/fetch.ts:3: export function fetchJson"
    );
    assert_eq!(text_of(&items[3]), "*** Begin Patch");
    assert_eq!(text_of(&items[4]), "Success. Updated src/fetch.ts");
    assert_eq!(text_of(&items[5]), "npm test");
    assert_eq!(text_of(&items[6]), "1 failed, 41 passed");
    assert_eq!(
        text_of(&items[9]),
        "You hit your usage limit. Try again later."
    );
    assert_eq!(text_of(&items[10]), "Turn aborted: interrupted");
}

#[test]
fn the_existing_codex_rollout_fixture_shows_its_errors() {
    let existing = include_str!("../../tests/fixtures/codex/rollout.jsonl");
    let items = decode_all(&Codex, existing);
    assert!(items.iter().any(|item| matches!(
        item,
        DialogueItem::Error { text, .. } if text.starts_with("You")
    )));
    assert!(items.iter().any(|item| matches!(
        item,
        DialogueItem::Error { text, .. } if text == "Turn aborted: interrupted"
    )));
}

fn numbered_file(path: &Path, lines: usize) {
    let mut text = String::new();
    for index in 0..lines {
        text.push_str(&format!(
            "{{\"type\":\"user\",\"timestamp\":\"2026-12-10T10:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"line {index}\"}}}}\n"
        ));
    }
    fs::write(path, text).expect("write the file");
}

#[test]
fn the_newest_page_and_older_pages_cover_a_long_file_once_in_order() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("long.jsonl");
    numbered_file(&path, 5_000);
    let newest = page::before(&path, &Claude, None, 50)
        .ok()
        .expect("newest page");
    assert_eq!(newest.items.len(), 50);
    assert_eq!(text_of(newest.items.last().expect("an item")), "line 4999");
    assert_eq!(text_of(&newest.items[0]), "line 4950");
    assert_eq!(newest.start, newest.items[0].offset());
    assert!(!newest.more);

    let mut older = newest.start;
    let mut seen = newest.items.len();
    let mut previous = newest.items[0].offset();
    while older > 0 {
        let page = page::before(&path, &Claude, Some(older), 50)
            .ok()
            .expect("older page");
        assert_eq!(page.end, older);
        assert!(page.items.last().expect("items").offset() < previous);
        previous = page.items[0].offset();
        seen += page.items.len();
        older = page.start;
    }
    assert_eq!(seen, 5_000);
}

#[test]
fn following_from_an_offset_returns_only_what_came_after() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("grow.jsonl");
    numbered_file(&path, 10);
    let first = page::after(&path, &Claude, 0, 100)
        .ok()
        .expect("first read");
    assert_eq!(first.items.len(), 10);
    assert_eq!(first.end, first.size);
    assert!(!first.more);

    let mut text = fs::read_to_string(&path).expect("read");
    text.push_str("{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"line 10\"}}\n");
    fs::write(&path, text).expect("append");
    let next = page::after(&path, &Claude, first.end, 100)
        .ok()
        .expect("next read");
    assert_eq!(next.items.len(), 1);
    assert_eq!(text_of(&next.items[0]), "line 10");
    assert_eq!(next.start, first.end);

    let limited = page::after(&path, &Claude, 0, 4)
        .ok()
        .expect("limited read");
    assert_eq!(limited.items.len(), 4);
    assert!(limited.more);
    let rest = page::after(&path, &Claude, limited.end, 100)
        .ok()
        .expect("rest");
    assert_eq!(rest.items.len(), 7);
}

#[test]
fn a_line_still_being_written_is_not_read_and_an_offset_past_the_file_expires() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("partial.jsonl");
    numbered_file(&path, 3);
    let complete = fs::metadata(&path).expect("metadata").len();
    let mut text = fs::read_to_string(&path).expect("read");
    text.push_str("{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"half");
    fs::write(&path, text).expect("append");

    let newest = page::before(&path, &Claude, None, 50).ok().expect("page");
    assert_eq!(newest.items.len(), 3);
    assert_eq!(newest.end, complete);
    assert!(newest.size > complete);
    assert!(!newest.more);
    let follow = page::after(&path, &Claude, complete, 50)
        .ok()
        .expect("follow");
    assert!(follow.items.is_empty());
    assert_eq!(follow.end, complete);

    let size = fs::metadata(&path).expect("metadata").len();
    assert!(matches!(
        page::after(&path, &Claude, size + 1, 50),
        Err(ReadError::Expired)
    ));
    assert!(matches!(
        page::before(&path, &Claude, Some(size + 1), 50),
        Err(ReadError::Expired)
    ));
}

#[test]
fn an_empty_file_has_nothing_to_show() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("empty.jsonl");
    fs::write(&path, "").expect("write");
    let page = page::before(&path, &Claude, None, 50).ok().expect("page");
    assert!(page.items.is_empty());
    assert_eq!((page.start, page.end, page.size), (0, 0, 0));
}

#[test]
fn a_binding_that_is_not_verified_says_why_and_reads_nothing() {
    let folder = tempfile::tempdir().expect("folder");
    for (verification, id, reason) in [
        (
            AdapterVerification::Pending,
            None,
            DialogueUnavailable::SessionPending,
        ),
        (
            AdapterVerification::Pending,
            Some("9f1c2d3e-0000-4000-8000-000000000021"),
            DialogueUnavailable::SessionPending,
        ),
        (
            AdapterVerification::Unverified,
            Some("9f1c2d3e-0000-4000-8000-000000000021"),
            DialogueUnavailable::SessionUnverified,
        ),
        (
            AdapterVerification::Verified,
            None,
            DialogueUnavailable::SessionPending,
        ),
    ] {
        let state = generation(AccountClient::ClaudeCode, verification, id, folder.path());
        let result = read(&state, &args("t")).ok().expect("an answer");
        assert_eq!(result.state, DialogueState::Unavailable);
        assert_eq!(result.reason, Some(reason));
        assert!(result.items.is_none() && result.end.is_none());
    }
}

#[test]
fn a_verified_binding_without_a_file_says_so() {
    let folder = tempfile::tempdir().expect("folder");
    let id = Some("9f1c2d3e-0000-4000-8000-000000000021");
    let claude = generation(
        AccountClient::ClaudeCode,
        AdapterVerification::Verified,
        id,
        folder.path(),
    );
    let result = read(&claude, &args("t")).ok().expect("an answer");
    assert_eq!(result.reason, Some(DialogueUnavailable::FileMissing));
    let qwen = generation(
        AccountClient::QwenCode,
        AdapterVerification::Verified,
        id,
        folder.path(),
    );
    let result = read(&qwen, &args("t")).ok().expect("an answer");
    assert_eq!(result.reason, Some(DialogueUnavailable::FileMissing));
}

#[test]
fn a_verified_codex_session_is_found_by_its_id_in_the_rollout_folders() {
    let folder = tempfile::tempdir().expect("folder");
    let id = "00000000-0000-7000-8000-000000000031";
    let day = folder.path().join("sessions/2026/12/10");
    fs::create_dir_all(&day).expect("folders");
    fs::write(
        day.join(format!("rollout-2026-12-10T11-00-00-{id}.jsonl")),
        CODEX,
    )
    .expect("rollout");
    fs::write(day.join("rollout-2026-12-10T12-00-00-other.jsonl"), "{}\n").expect("other");
    let state = generation(
        AccountClient::Codex,
        AdapterVerification::Verified,
        Some(id),
        folder.path(),
    );
    let result = read(&state, &args("t")).ok().expect("an answer");
    assert_eq!(result.state, DialogueState::Available);
    assert_eq!(result.items.expect("items").len(), 11);
    assert_eq!(result.older, Some(false));
    assert_eq!(result.session_id.as_deref(), Some(id));

    let other = generation(
        AccountClient::Codex,
        AdapterVerification::Verified,
        Some("00000000-0000-7000-8000-000000000099"),
        folder.path(),
    );
    let result = read(&other, &args("t")).ok().expect("an answer");
    assert_eq!(result.reason, Some(DialogueUnavailable::FileMissing));
}

#[test]
fn a_kept_codex_home_needs_the_hook_and_a_new_generations_report() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let paths = ade_platform::fake::test_paths(&root, "t1").unwrap();
    // Codex keys a hook by the path of its file, and the core names that file by the platform's
    // canonical home. On Windows that form drops the `\\?\` prefix `std::fs::canonicalize` adds
    // (platform.md 4.3), so the expected keys start from the same form.
    let root = paths.canonicalize(&root).unwrap().as_path().to_owned();
    let home = root.join("kept");
    let sessions = home.join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let data = &paths.dirs().data;
    let home_fs = StdFs::new(paths.clone());
    let hooks = home.join("hooks.json");
    let config = home.join("config.toml");
    let id = "00000000-0000-7000-8000-000000000031";
    fs::write(
        sessions.join(format!("rollout-2026-12-10T11-00-00-{id}.jsonl")),
        CODEX,
    )
    .unwrap();
    let pending = generation(
        AccountClient::Codex,
        AdapterVerification::Pending,
        None,
        &home,
    );
    let args = args("t");

    let setup = codex_hooks::dialogue_setup(&home_fs, &home, data, true, false);
    assert_eq!(setup.state, CodexHookSetupState::Missing);
    assert!(!hooks.exists());
    assert!(!config.exists());
    assert!(setup.hook_revision.is_some());
    let core = root.join("ade-core");
    fs::write(&core, b"fixture core").unwrap();
    assert_eq!(
        read(&pending, &args).ok().unwrap().reason,
        Some(DialogueUnavailable::SessionPending)
    );

    // Kept homes append ADE's group so existing hook indices keep their meaning.
    let existing = serde_json::json!({
        "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "echo existing"}]}]}
    });
    fs::write(&hooks, existing.to_string()).unwrap();
    let setup = codex_hooks::dialogue_setup(&home_fs, &home, data, true, false);
    codex_hooks::install_kept(paths.clone(), &home, &core, &setup.hook_revision.unwrap()).unwrap();
    assert_eq!(
        fs::read(codex_hooks::forwarder(data)).unwrap(),
        b"fixture core"
    );
    let installed = fs::read_to_string(&hooks).unwrap();
    let installed_hooks: serde_json::Value = serde_json::from_str(&installed).unwrap();
    assert_eq!(
        installed_hooks["hooks"]["SessionStart"][0],
        existing["hooks"]["SessionStart"][0]
    );
    assert_eq!(
        codex_hooks::dialogue_setup(&home_fs, &home, data, true, false).state,
        CodexHookSetupState::ApprovalNeeded,
    );
    let mut table = toml::Table::new();
    let mut states: toml::Table = codex_hooks::expected(&home, data)
        .into_iter()
        .map(|hook| {
            let entry = toml::Table::from_iter([(
                "trusted_hash".to_owned(),
                toml::Value::String("sha256:fixture".to_owned()),
            )]);
            let key = if hook.event_name == "sessionStart" {
                format!("{}:1:0", hook.key.strip_suffix(":0:0").unwrap())
            } else {
                hook.key
            };
            (key, toml::Value::Table(entry))
        })
        .collect();
    let existing_key = format!("{}:session_start:0:0", hooks.display());
    let existing_entry = toml::Table::from_iter([
        (
            "trusted_hash".to_owned(),
            toml::Value::String("sha256:existing".to_owned()),
        ),
        ("enabled".to_owned(), toml::Value::Boolean(false)),
    ]);
    states.insert(existing_key, toml::Value::Table(existing_entry));
    table.insert(
        "hooks".to_owned(),
        toml::Value::Table(toml::Table::from_iter([(
            "state".to_owned(),
            toml::Value::Table(states),
        )])),
    );
    let approval = toml::to_string(&table).unwrap();
    fs::write(&config, &approval).unwrap();
    assert_eq!(
        codex_hooks::dialogue_setup(&home_fs, &home, data, true, false).state,
        CodexHookSetupState::ApprovalRecorded,
    );
    assert_eq!(
        codex_hooks::session_start_approved(&home_fs, &home, data),
        Some(true),
        "the account must recognize approval at the same group index as Dialogue",
    );
    assert_eq!(fs::read_to_string(&hooks).unwrap(), installed);
    assert_eq!(fs::read_to_string(&config).unwrap(), approval);
    assert_eq!(
        read(&pending, &args).ok().unwrap().reason,
        Some(DialogueUnavailable::SessionPending)
    );

    let mut next = pending;
    next.generation = 2;
    let start = ReportArgs {
        terminal_id: args.terminal_id.clone(),
        generation: next.generation,
        source: AdapterReportSource::CodexHook,
        event: Some("SessionStart".into()),
        payload: serde_json::Map::from_iter([
            ("session_id".into(), id.into()),
            ("source".into(), "startup".into()),
        ]),
        truncated: false,
        payload_bytes: 0,
        host: None,
    };
    assert!(crate::agents::codex_binding::observe(&mut next, &start, 0));
    assert_eq!(
        next.binding.session.verification,
        AdapterVerification::Verified
    );
    let result = read(&next, &args).ok().unwrap();
    assert_eq!(result.generation, Some(2));
    assert_eq!(result.items.unwrap().len(), 11);
}

#[test]
fn scoped_codex_approval_survives_a_hooks_file_rewrite() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().canonicalize().unwrap();
    let paths = ade_platform::fake::test_paths(&home, "t1").unwrap();
    let fs = StdFs::new(paths.clone());
    let data = &paths.dirs().data;
    let flags = codex_hooks::session_flags(data);
    let definitions = codex_hooks::ade_document(data);
    assert_eq!(flags.len(), 4);
    for (args, (event, _, _)) in flags.as_chunks::<2>().0.iter().zip(codex_hooks::EVENTS) {
        assert_eq!(args[0], "-c");
        let parsed: toml::Table = toml::from_str(&args[1]).unwrap();
        assert_eq!(
            serde_json::to_value(parsed).unwrap(),
            serde_json::json!({"hooks": {(event): definitions["hooks"][event]}}),
        );
    }

    assert_eq!(
        codex_hooks::scoped_dialogue_setup(&fs, &home, false).state,
        CodexHookSetupState::ApprovalNeeded,
    );
    let key_source = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        r"C:\<session-flags>\config.toml"
    } else {
        "/<session-flags>/config.toml"
    };
    let state = codex_hooks::EVENTS
        .iter()
        .map(|(_, _, label)| {
            format!("[hooks.state.'{key_source}:{label}:0:0']\ntrusted_hash = 'sha256:fixture'\n")
        })
        .collect::<String>();
    fs::write(home.join("config.toml"), &state).unwrap();
    let hooks = home.join("hooks.json");
    fs::write(&hooks, definitions.to_string()).unwrap();
    assert_eq!(
        codex_hooks::scoped_dialogue_setup(&fs, &home, false).state,
        CodexHookSetupState::ApprovalRecorded,
    );
    let rewritten =
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo existing"}]}]}}"#;
    fs::write(&hooks, rewritten).unwrap();
    let setup = codex_hooks::scoped_dialogue_setup(&fs, &home, false);
    assert_eq!(setup.state, CodexHookSetupState::ApprovalRecorded);
    assert!(setup.hook_revision.is_none());
    assert_eq!(fs::read_to_string(hooks).unwrap(), rewritten);

    fs::write(
        home.join("config.toml"),
        format!("{state}enabled = false\n"),
    )
    .unwrap();
    assert_eq!(
        codex_hooks::scoped_dialogue_setup(&fs, &home, false).state,
        CodexHookSetupState::ApprovalNeeded,
    );
}

fn kinds(items: &[DialogueItem]) -> Vec<&'static str> {
    items
        .iter()
        .map(|item| match item {
            DialogueItem::Message {
                role: DialogueRole::User,
                ..
            } => "user",
            DialogueItem::Message { .. } => "assistant",
            DialogueItem::ToolCall { .. } => "call",
            DialogueItem::ToolResult { is_error: true, .. } => "failed",
            DialogueItem::ToolResult { .. } => "result",
            DialogueItem::Error { .. } => "error",
            DialogueItem::Compaction { .. } => "compaction",
            DialogueItem::Notice { .. } => "note",
        })
        .collect()
}

const RECORDED_KINDS: [&str; 12] = [
    "user",
    "assistant",
    "call",
    "result",
    "assistant",
    "user",
    "assistant",
    "call",
    "failed",
    "assistant",
    "user",
    "error",
];

/// The reader's items for a recording are the golden file's, to the byte offsets.
fn assert_golden(source: &dyn Source, recorded: &str, golden: &str) {
    let golden: serde_json::Value = serde_json::from_str(golden).expect("golden items");
    assert_eq!(golden["size"], recorded.len());
    let items = serde_json::to_value(decode_all(source, recorded)).expect("items as JSON");
    assert_eq!(items, golden["items"]);
}

#[test]
fn a_recorded_claude_session_shows_a_turn_a_call_a_failed_call_and_an_api_error() {
    assert_golden(&Claude, CLAUDE_RECORDED, CLAUDE_RECORDED_ITEMS);
    let items = decode_all(&Claude, CLAUDE_RECORDED);
    assert_eq!(kinds(&items), RECORDED_KINDS);
    assert_eq!(text_of(&items[0]), "TOOL_OK run a command");
    assert_eq!(text_of(&items[2]), "echo hello from the tool");
    assert_eq!(text_of(&items[3]), "hello from the tool");
    assert_eq!(text_of(&items[7]), "ls /nonexistent-dir-for-the-recording");
    assert!(text_of(&items[8]).starts_with("Exit code 2\nls: cannot access"));
    assert_eq!(
        text_of(&items[11]),
        "API Error: 400 The recorded request was refused by the fake server"
    );
}

/// Neither the hooks' output nor the summary stands as the person's words.
#[test]
fn a_recorded_compaction_is_one_item_that_holds_the_summary() {
    let recording: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/claude/recorded-compaction.json"
    ))
    .unwrap();
    let read = |rows: &str| {
        let rows = recording[rows].as_array().unwrap();
        rows.iter()
            .flat_map(|row| Claude.decode(row.to_string().as_bytes(), 0))
            .collect::<Vec<_>>()
    };
    let summary =
        "This session is being continued from a previous conversation. A made-up summary.";
    let items = read("transcript_auto");
    assert_eq!(kinds(&items), ["compaction"]);
    assert_eq!(text_of(&items[0]), summary);
    // Claude Code records the command below what it did.
    let items = read("transcript_manual");
    assert_eq!(kinds(&items), ["compaction", "user"]);
    assert_eq!(text_of(&items[0]), summary);
    assert_eq!(text_of(&items[1]), "/compact");

    let command = json!({"type": "user", "message": {"role": "user", "content":
        "<command-name>/compact</command-name>\n<command-args>keep the plan</command-args>"}});
    let items = Claude.decode(command.to_string().as_bytes(), 0);
    assert_eq!(text_of(&items[0]), "/compact keep the plan");
}

#[test]
fn a_recorded_codex_session_shows_a_turn_a_call_a_failed_call_and_an_api_error() {
    assert_golden(&Codex, CODEX_RECORDED, CODEX_RECORDED_ITEMS);
    let items = decode_all(&Codex, CODEX_RECORDED);
    assert_eq!(kinds(&items), RECORDED_KINDS);
    assert_eq!(text_of(&items[0]), "TOOL_OK run a command");
    assert_eq!(text_of(&items[2]), "echo hello from the tool");
    assert_eq!(text_of(&items[3]), "hello from the tool");
    assert_eq!(text_of(&items[7]), "ls /nonexistent-dir-for-the-recording");
    // The exit code in the result's header marks the failure; the header is cut.
    assert_eq!(
        text_of(&items[8]),
        "ls: cannot access '/nonexistent-dir-for-the-recording': No such file or directory"
    );
    // The provider's JSON body gives its message.
    assert_eq!(
        text_of(&items[11]),
        "The recorded request was refused by the fake server"
    );
}

fn write_lines(path: &Path, lines: &[String]) {
    let mut text = String::new();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    fs::write(path, text).expect("write the file");
}

fn user_line(text: &str) -> String {
    format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}")
}

#[test]
fn a_record_above_8_mib_is_skipped_in_both_directions_and_the_page_goes_on() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("huge.jsonl");
    // A valid record of about 20 MiB, longer than the reader's chunks, between
    // valid turns and at the head of the file.
    let huge = user_line(&"z".repeat(20 * 1024 * 1024));
    write_lines(
        &path,
        &[
            huge.clone(),
            user_line("first"),
            user_line("second"),
            huge,
            user_line("third"),
            user_line("fourth"),
        ],
    );
    let backward = page::before(&path, &Claude, None, 50)
        .ok()
        .expect("a page that spans the large records");
    let texts: Vec<&str> = backward.items.iter().map(text_of).collect();
    assert_eq!(texts, ["first", "second", "third", "fourth"]);
    assert_eq!(backward.start, 0);

    // Paging toward the start from the middle of the file crosses the first large
    // record too.
    let middle = backward.items[2].offset();
    let earlier = page::before(&path, &Claude, Some(middle), 50)
        .ok()
        .expect("an older page");
    let texts: Vec<&str> = earlier.items.iter().map(text_of).collect();
    assert_eq!(texts, ["first", "second"]);
    assert_eq!(earlier.start, 0);

    let forward = page::after(&path, &Claude, 0, 50)
        .ok()
        .expect("a followed page");
    let texts: Vec<&str> = forward.items.iter().map(text_of).collect();
    assert_eq!(texts, ["first", "second", "third", "fourth"]);
}

#[test]
fn a_record_of_exactly_8_mib_is_read_and_one_byte_more_is_skipped_in_both_directions() {
    const MAX: usize = 8 * 1024 * 1024;
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("edge.jsonl");
    // The limit counts the line with its newline, as the forward read does.
    let base = user_line("").len();
    let exact = user_line(&"e".repeat(MAX - 1 - base));
    let over = user_line(&"o".repeat(MAX - base));
    assert_eq!(exact.len() + 1, MAX);
    assert_eq!(over.len() + 1, MAX + 1);
    write_lines(
        &path,
        &[
            user_line("first"),
            exact,
            user_line("second"),
            over,
            user_line("third"),
        ],
    );
    let lengths = |items: &[DialogueItem]| -> Vec<usize> {
        items.iter().map(|item| text_of(item).len()).collect()
    };
    // The 8 MiB record is read (its text cut to 8,000 characters); the one byte
    // longer is not.
    let backward = page::before(&path, &Claude, None, 50).ok().expect("page");
    assert_eq!(lengths(&backward.items), [5, 8_000, 6, 5]);
    assert_eq!(backward.start, 0);
    let forward = page::after(&path, &Claude, 0, 50).ok().expect("page");
    assert_eq!(lengths(&forward.items), [5, 8_000, 6, 5]);
}

#[test]
fn lines_that_yield_nothing_end_a_backward_read_without_items() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("noise.jsonl");
    let mut lines = vec![user_line("only")];
    lines.extend((0..50_000).map(|_| "{\"type\":\"queue-operation\"}".to_owned()));
    write_lines(&path, &lines);
    let page = page::before(&path, &Claude, None, 50).ok().expect("page");
    let texts: Vec<&str> = page.items.iter().map(text_of).collect();
    assert_eq!(texts, ["only"]);
    assert_eq!(page.start, 0);
}

fn rollout(home: &Path, id: &str, text: &str) -> PathBuf {
    let day = home.join("sessions/2026/12/11");
    fs::create_dir_all(&day).expect("folders");
    let path = day.join(format!("rollout-2026-12-11T08-50-44-{id}.jsonl"));
    fs::write(&path, text).expect("rollout");
    path
}

#[test]
fn a_verified_codex_generation_gets_growth_from_its_source() {
    let folder = tempfile::tempdir().expect("folder");
    let id = "01a262cb-acf6-7810-8b9e-b2ac4677035b";
    let path = rollout(folder.path(), id, CODEX_RECORDED);
    let state = generation(
        AccountClient::Codex,
        AdapterVerification::Verified,
        Some(id),
        folder.path(),
    );
    let mut watch = Watch::default();
    let size = fs::metadata(&path).expect("metadata").len();
    assert_eq!(watch.grown(&state, 0), Some(size));
    assert_eq!(watch.grown(&state, 250), None);

    let mut text = fs::read_to_string(&path).expect("read");
    text.push_str("{\"timestamp\":\"2026-12-11T01:51:00.000Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"turn_aborted\",\"reason\":\"interrupted\"}}\n");
    fs::write(&path, &text).expect("append");
    assert_eq!(watch.grown(&state, 500), Some(text.len() as u64));
    assert_eq!(watch.grown(&state, 750), None);
}

#[test]
fn the_watch_waits_for_a_verified_binding_and_for_a_missing_file() {
    let folder = tempfile::tempdir().expect("folder");
    let id = "01a262cb-acf6-7810-8b9e-b2ac4677035b";
    let mut watch = Watch::default();
    let pending = generation(
        AccountClient::Codex,
        AdapterVerification::Pending,
        None,
        folder.path(),
    );
    assert_eq!(watch.grown(&pending, 0), None);
    let verified = generation(
        AccountClient::Codex,
        AdapterVerification::Verified,
        Some(id),
        folder.path(),
    );
    // The file is not there yet: no event, and the search is not repeated before
    // the pause is over.
    assert_eq!(watch.grown(&verified, 0), None);
    let path = rollout(folder.path(), id, CODEX_RECORDED);
    let size = fs::metadata(&path).expect("metadata").len();
    assert_eq!(watch.grown(&verified, 1_000), None);
    assert_eq!(watch.grown(&verified, 6_000), Some(size));
    // A binding that stops being verified forgets the file.
    assert_eq!(watch.grown(&pending, 6_250), None);
    assert_eq!(watch.grown(&verified, 6_500), Some(size));
}

fn claude_session(home: &Path, id: &str) -> (Generation, PathBuf) {
    let projects = home.join("projects/p");
    fs::create_dir_all(&projects).expect("folders");
    let path = projects.join(format!("{id}.jsonl"));
    if !path.exists() {
        fs::write(&path, user_line("first") + "\n").expect("transcript");
    }
    let mut state = generation(
        AccountClient::ClaudeCode,
        AdapterVerification::Verified,
        Some(id),
        home,
    );
    state.confirmation = Some(Confirmation::Confirmed(SessionStartEvidence {
        generation: 1,
        source: StartSource::Startup,
        session_id: id.to_owned(),
        transcript_path: Some(path.clone()),
    }));
    (state, path)
}

#[test]
fn the_watch_reports_when_the_first_transcript_grace_ends() {
    let folder = tempfile::tempdir().expect("folder");
    let home = folder.path().canonicalize().expect("home");
    let (mut state, path) = claude_session(&home, "10000000-0000-4000-8000-000000000003");
    fs::remove_file(&path).expect("remove transcript");
    let mut watch = Watch::default();
    assert_eq!(watch.grown(&state, 0), None);
    state.last_prompt_submit = Some(1_000);
    assert_eq!(watch.grown(&state, 5_000), None);
    assert_eq!(watch.grown(&state, 10_999), None);
    assert_eq!(watch.grown(&state, 11_000), Some(0));
    assert_eq!(watch.grown(&state, 11_001), None);
    fs::write(&path, "{}\n").expect("first record");
    assert_eq!(watch.grown(&state, 16_000), Some(3));
}

#[test]
fn growth_follows_the_bound_claude_session_and_not_an_older_file_that_sorts_first() {
    let folder = tempfile::tempdir().expect("folder");
    let home = folder.path().canonicalize().expect("home");
    let old = "10000000-0000-4000-8000-000000000001";
    let new = "20000000-0000-4000-8000-000000000002";
    let (_, old_path) = claude_session(&home, old);
    let (mut state, new_path) = claude_session(&home, new);
    // What `/clear` leaves behind: the old session's observed length stays in the
    // generation and sorts before the new one's file.
    state.usage_ends.insert(old_path, 7);
    let mut watch = Watch::default();
    let size = fs::metadata(&new_path).expect("metadata").len();
    assert_eq!(watch.grown(&state, 0), Some(size));
    let mut text = fs::read_to_string(&new_path).expect("read");
    text.push_str(&(user_line("second") + "\n"));
    fs::write(&new_path, &text).expect("append");
    assert_eq!(watch.grown(&state, 250), Some(text.len() as u64));
    assert_eq!(watch.grown(&state, 500), None);

    // The session changes: the watch moves to the new file at once.
    let (other, other_path) = claude_session(&home, old);
    let size = fs::metadata(&other_path).expect("metadata").len();
    assert_eq!(watch.grown(&other, 750), Some(size));
}

/// ADE-83 measurement, run by hand: `cargo test -p ade-core dialogue::tests::measure
/// -- --ignored --nocapture`. A 5,000-line transcript of realistic line sizes: the
/// core's first page and the read of one appended line.
#[test]
#[ignore = "a measurement, not a check"]
fn measure_a_5000_line_transcript() {
    use std::{io::Write, time::Instant};
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("long.jsonl");
    let mut file = fs::File::create(&path).expect("file");
    let filler = "x".repeat(1_500);
    for index in 0..5_000 {
        let line = match index % 5 {
            0 => format!(
                "{{\"type\":\"user\",\"timestamp\":\"2026-12-10T10:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"request {index}\"}}}}"
            ),
            1 | 4 => format!(
                "{{\"type\":\"assistant\",\"timestamp\":\"2026-12-10T10:00:00.000Z\",\"message\":{{\"model\":\"m\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"answer {index} {filler}\"}}],\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}}}"
            ),
            2 => format!(
                "{{\"type\":\"assistant\",\"timestamp\":\"2026-12-10T10:00:00.000Z\",\"message\":{{\"model\":\"m\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"t{index}\",\"name\":\"Bash\",\"input\":{{\"command\":\"npm test\"}}}}],\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}}}"
            ),
            _ => format!(
                "{{\"type\":\"user\",\"timestamp\":\"2026-12-10T10:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"t{}\",\"content\":\"{}\"}}]}}}}",
                index - 1,
                "y".repeat(4_000)
            ),
        };
        writeln!(file, "{line}").expect("write");
    }
    drop(file);
    let bytes = fs::metadata(&path).expect("metadata").len();
    let started = Instant::now();
    let newest = page::before(&path, &Claude, None, 50).ok().expect("page");
    let first = started.elapsed();
    let started = Instant::now();
    let mut older = newest.start;
    let mut pages = 0;
    while older > 0 {
        older = page::before(&path, &Claude, Some(older), 50)
            .ok()
            .expect("older")
            .start;
        pages += 1;
    }
    let all = started.elapsed();
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("append");
    let mut appended = Vec::new();
    let mut from = newest.end;
    for index in 0..20 {
        writeln!(
            file,
            "{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"new {index}\"}}}}"
        )
        .expect("write");
        let started = Instant::now();
        let next = page::after(&path, &Claude, from, 200).ok().expect("follow");
        appended.push(started.elapsed());
        assert_eq!(next.items.len(), 1);
        from = next.end;
    }
    appended.sort();
    println!(
        "ADE-83 core measure: file={bytes} bytes, 5000 lines, first page {first:?} ({} items), all {pages} older pages {all:?}, one appended line: median {:?}, max {:?}",
        newest.items.len(),
        appended[10],
        appended[19]
    );
}

/// A row under the person's role, with the kind of sender Claude Code records beside it.
fn claude_row(content: serde_json::Value, origin: Option<&str>) -> Vec<DialogueItem> {
    let mut row = json!({"type": "user", "message": {"role": "user", "content": content}});
    if let Some(kind) = origin {
        row["origin"] = json!({"kind": kind});
    }
    Claude.decode(row.to_string().as_bytes(), 0)
}

fn notes(items: &[DialogueItem]) -> Vec<DialogueNotice> {
    items
        .iter()
        .map(|item| match item {
            DialogueItem::Notice { notice, .. } => *notice,
            other => panic!("expected a note, got {other:?}"),
        })
        .collect()
}

fn notification(inside: &str) -> String {
    format!("<task-notification>\n{inside}\n</task-notification>")
}

const COMMAND_ENDED: &str = "<task-id>t1</task-id>\n<status>completed</status>\n\
    <summary>Background command \"Wait\" completed (exit code 0)</summary>";
const MONITOR_EVENT: &str = "<task-id>t2</task-id>\n<summary>Monitor event: \"log\"</summary>\n\
    <event><status>completed</status></event>";

#[test]
fn a_task_notification_is_a_quiet_note_of_what_it_tells() {
    use DialogueNotice::{CommandEnded, TaskEnded, TaskUpdate};
    let failed = "<status>failed</status>\n\
        <summary>Background command \"Build\" failed with exit code 1</summary>";
    let monitor_ended = "<status>completed</status>\n\
        <summary>Monitor \"log\" stream ended</summary>\n<event>last line</event>";
    let unknown = "<status>paused</status>\n<summary>Something new happened</summary>";
    let unnamed = "<summary>Something new happened</summary>";
    for (inside, expected) in [
        (COMMAND_ENDED, CommandEnded),
        (failed, CommandEnded),
        (MONITOR_EVENT, TaskUpdate),
        (monitor_ended, TaskEnded),
        (unknown, TaskEnded),
        (unnamed, TaskUpdate),
    ] {
        let items = claude_row(json!(notification(inside)), Some("task-notification"));
        assert_eq!(notes(&items), [expected], "{inside}");
    }
    // A row of an older version names no sender, and a row may hold its text in a block.
    let old = claude_row(json!(notification(COMMAND_ENDED)), None);
    assert_eq!(notes(&old), [CommandEnded]);
    let block = json!([{"type": "text", "text": notification(MONITOR_EVENT)}]);
    assert_eq!(notes(&claude_row(block, None)), [TaskUpdate]);
    let both = format!(
        "{}\n{}",
        notification(COMMAND_ENDED),
        notification(MONITOR_EVENT)
    );
    let items = claude_row(json!(both), None);
    assert_eq!(notes(&items), [CommandEnded, TaskUpdate]);
    assert_eq!(
        items.iter().map(DialogueItem::offset).collect::<Vec<_>>(),
        [0, 0]
    );
}

#[test]
fn an_interruption_and_a_commands_output_are_quiet_notes() {
    for said in [
        "[Request interrupted by user]",
        "[Request interrupted by user for tool use]",
    ] {
        let items = claude_row(json!([{"type": "text", "text": said}]), None);
        assert_eq!(notes(&items), [DialogueNotice::Interrupted], "{said}");
    }
    let answered = "<local-command-stdout>Set model to opus</local-command-stdout>";
    let items = claude_row(json!(answered), None);
    assert_eq!(notes(&items), [DialogueNotice::CommandAnswer]);
    let silent = claude_row(json!("<local-command-stdout></local-command-stdout>"), None);
    assert_eq!(silent, []);
}

#[test]
fn a_persons_words_stay_theirs_whole() {
    let notice = notification(COMMAND_ENDED);
    let theirs = |content: String, origin: Option<&str>| {
        let items = claude_row(json!(content), origin);
        assert_eq!(kinds(&items), ["user"], "{content}");
        assert_eq!(text_of(&items[0]), content);
    };
    // Words beside a note, before it and after it.
    theirs(format!("Why does this show?\n{notice}"), None);
    theirs(format!("{notice}\nand what now?"), None);
    let output = "<local-command-stdout>ok</local-command-stdout>";
    theirs(format!("{output} is what it printed"), None);
    // What Claude Code marks as the person's is theirs, whatever it looks like.
    theirs(notice.clone(), Some("human"));
    theirs("[Request interrupted by user]".into(), Some("human"));
    theirs(output.into(), Some("human"));
    // A tag that is not known, or not closed, is left as it is.
    theirs("<brand-new-note>x</brand-new-note>".into(), None);
    theirs("<bash-input>ls</bash-input>".into(), None);
    theirs("<task-notification> with no end".into(), None);
    // A block of its own beside a note keeps its words.
    let blocks = json!([
        {"type": "text", "text": notice},
        {"type": "text", "text": "Go on"}
    ]);
    let items = claude_row(blocks, None);
    assert_eq!(kinds(&items), ["note", "user"]);
    assert_eq!(text_of(&items[1]), "Go on");
}

#[test]
fn a_command_row_reads_as_the_person_typed_it() {
    let row = |name: &str, args: &str| {
        format!(
            "<command-name>/{name}</command-name>\n            \
             <command-message>{name}</command-message>\n            \
             <command-args>{args}</command-args>"
        )
    };
    for (content, typed) in [
        (row("model", "opus"), "/model opus"),
        (row("usage", ""), "/usage"),
        // A command that calls a skill writes its message block before its name.
        (
            "<command-message>review</command-message>\n\
             <command-name>/review</command-name>\n\
             <command-args>the last commit</command-args>"
                .to_owned(),
            "/review the last commit",
        ),
    ] {
        let items = claude_row(json!(content), None);
        assert_eq!(kinds(&items), ["user"]);
        assert_eq!(text_of(&items[0]), typed);
    }
    // Marked as the person's, it still reads as they typed it.
    let items = claude_row(json!(row("model", "opus")), Some("human"));
    assert_eq!(text_of(&items[0]), "/model opus");
    let beside = format!("{} and then some words", row("model", "opus"));
    let items = claude_row(json!(beside), None);
    assert_eq!(text_of(&items[0]), beside);
}

/// A row the person sent, read as `dialogue.read` reads it: its words, where the pastes stand in
/// them, and whether they were cut.
fn pasted_row(said: &str) -> (String, Vec<(u32, u32)>, bool) {
    let row = json!({"type": "user", "origin": {"kind": "human"},
        "message": {"role": "user", "content": said}});
    let options = super::ReadOptions {
        unwrap_pastes: true,
        ..Default::default()
    };
    let items = Claude.decode_with(row.to_string().as_bytes(), 0, options);
    let [
        DialogueItem::Message {
            text,
            pastes,
            truncated,
            ..
        },
    ] = items.as_slice()
    else {
        panic!("one message of {said:?}: {items:?}");
    };
    let places = pastes.iter().map(|paste| (paste.start, paste.end));
    (text.clone(), places.collect(), *truncated)
}

fn wrapped(id: &str, paste: &str) -> String {
    format!("<pasted_content id=\"{id}\">\n{paste}\n</pasted_content id=\"{id}\">")
}

#[test]
fn a_paste_is_read_without_its_wrapper() {
    let alone = format!("\n\n{}\n", wrapped("0a1f", "one\ntwo"));
    assert_eq!(
        pasted_row(&alone),
        ("one\ntwo".to_owned(), vec![(0, 7)], false)
    );
    let first = wrapped("0a1f", "x");
    assert_eq!(pasted_row(&first), ("x".to_owned(), vec![(0, 1)], false));
    let around = format!("See this: \n\n{}\n\nWhy?", wrapped("0a1f", "log line"));
    assert_eq!(
        pasted_row(&around),
        (
            "See this: \nlog line\nWhy?".to_owned(),
            vec![(11, 19)],
            false
        )
    );
    // Two pastes of one message share their id.
    let two = format!(
        "\n\n{}\n\n\n{}\n",
        wrapped("77ee", "first"),
        wrapped("77ee", "second")
    );
    assert_eq!(
        pasted_row(&two),
        ("first\nsecond".to_owned(), vec![(0, 5), (6, 12)], false)
    );
    // A tag of another kind is part of what was pasted, as are the paste's own line breaks.
    let inside = "\n<task-notification>\n<status>completed</status>\n</task-notification>\n";
    let (words, places, _) = pasted_row(&wrapped("0a1f", inside));
    assert_eq!((words.as_str(), places.len()), (inside, 1));
    // The places count in UTF-16 units, as the interface does.
    let wide = format!("𝄞 ноты\n\n{}", wrapped("beef", "да"));
    assert_eq!(
        pasted_row(&wide),
        ("𝄞 ноты\nда".to_owned(), vec![(8, 10)], false)
    );
}

#[test]
fn a_wrapper_in_doubt_stays_as_written() {
    let whole = wrapped("0a1f", "x");
    for said in [
        // No blank line before it.
        format!("words {whole}"),
        format!("words\n{whole}"),
        // Another id closes it.
        "\n\n<pasted_content id=\"0a1f\">\nx\n</pasted_content id=\"0a20\">\n".to_owned(),
        // An attribute that was never seen.
        "\n\n<pasted_content id=\"0a1f\" path=\"/p\">\nx\n</pasted_content id=\"0a1f\">\n"
            .to_owned(),
        // Unclosed.
        "\n\n<pasted_content id=\"0a1f\">\nx".to_owned(),
        // Not the client's id.
        format!("\n\n{}", wrapped("0A1F", "x")),
        format!("\n\n{}", wrapped("0a1f2", "x")),
        // Words run on from the closing tag.
        format!("\n\n{whole} tail"),
        // Nothing was pasted.
        format!("\n\n{}", wrapped("0a1f", " ")),
        // One whole wrapper beside one that is not: all of it stays.
        format!("\n\n{whole}\n\n<pasted_content id=\"0a1f\">\ny"),
    ] {
        assert_eq!(pasted_row(&said), (said.clone(), Vec::new(), false));
    }
}

#[test]
fn a_cut_inside_a_paste_ends_its_place_with_the_text() {
    let long = "ж".repeat(9_000);
    let said = format!(
        "Read\n\n{}\n\n\n{}\n",
        wrapped("0a1f", &long),
        wrapped("0a1f", "past the cut")
    );
    let (words, places, truncated) = pasted_row(&said);
    assert_eq!(words, format!("Read\n{}", "ж".repeat(7_995)));
    assert_eq!((places, truncated), (vec![(5, 8_000)], true));
}
