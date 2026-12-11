use std::{fs, path::Path};

use super::{ReadError, Source, claude::Claude, codex::Codex, page, read};
use crate::{
    claude::Generation,
    wire::agents::{
        AccountClient, AdapterBinding, AdapterBoundBy, AdapterSession, AdapterSessionMode,
        AdapterState, AdapterVerification, DialogueItem, DialogueReadArgs, DialogueRole,
        DialogueState, DialogueUnavailable,
    },
};

const CLAUDE: &str = include_str!("../../tests/fixtures/claude/dialogue.jsonl");
const CODEX: &str = include_str!("../../tests/fixtures/codex/dialogue.jsonl");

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
        | DialogueItem::Error { text, .. } => text,
        DialogueItem::ToolCall { summary, .. } => summary,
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
fn a_verified_binding_without_a_file_or_a_reader_says_so() {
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
    assert_eq!(result.reason, Some(DialogueUnavailable::UnsupportedClient));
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
