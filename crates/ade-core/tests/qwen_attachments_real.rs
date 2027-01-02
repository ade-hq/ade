//! ADE-1206: the official Qwen Code TUI through the real core and terminal IPC on Linux,
//! proving the exact planned Qwen writer bytes from `crates/ade-core/src/pty/attachments.rs`
//! (raw image path, quoted file path, and backtick-fenced path-only with the separator space
//! after `\x1b[201~`), including consecutive insertions and an apostrophe in the checkout path.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::ZlibDecoder;
use serde_json::{Value, json};

#[allow(dead_code)] // The shared real-client fixture has helpers for other cases.
#[path = "fixtures/real_client.rs"]
mod real_client;
#[path = "fixtures/qwen_attachments_stand_in.rs"]
mod stand_in;
use real_client::Core;
use stand_in::{CHAT, Request};

const MODEL: &str = "qwen3.5-plus";
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAAEklEQVR4nGN4LuMvfzTCyPMqABMiA98JNQ7jAAAAAElFTkSuQmCC";
const PIXELS: [[u8; 3]; 3] = [[231, 28, 79], [31, 197, 88], [50, 73, 213]];
const PHOTO: &str = ".adehq/attachments/ade1206 фото.png";
const PHOTO_NAME: &str = "ade1206 фото.png";
const NOTE: &str = ".adehq/attachments/ade1206 заметка.txt";
const NOTE_NAME: &str = "ade1206 заметка.txt";
const NOTE_TEXT: &str = "ADE-1206 payload\nСтрока с пробелами и Unicode.";
const MISSING: &str = ".adehq/attachments/ade1206 пропуск.png";
const MISSING_NAME: &str = "ade1206 пропуск.png";
const APOSTROPHE_PROJECT: &str = "Qwen's project";
const WARMUP: &str = "ADE-1206 Qwen warm-up";
const IMAGE_BEFORE: &str = "ADE1206_QWEN_IMAGE_BEFORE";
const IMAGE_AFTER: &str = "ADE1206_QWEN_IMAGE_AFTER";
const READ_NOTE: &str = "ADE1206_QWEN_READ_NOTE";
const FENCED_AFTER: &str = "ADE1206_QWEN_FENCED_AFTER";
const MISSING_AFTER: &str = "ADE1206_QWEN_MISSING_AFTER";
const CONSECUTIVE_AFTER: &str = "ADE1206_QWEN_CONSECUTIVE_AFTER";
const APOSTROPHE_IMAGE_AFTER: &str = "ADE1206_QWEN_APOSTROPHE_IMAGE";
const APOSTROPHE_NOTE_AFTER: &str = "ADE1206_QWEN_APOSTROPHE_NOTE";
const APOSTROPHE_FENCED_AFTER: &str = "ADE1206_QWEN_APOSTROPHE_FENCED";
const CALL_ID: &str = "call_ade1206_qwen_read";
const WAIT: Duration = Duration::from_secs(30);
const OBSERVE: Duration = Duration::from_secs(1);
const DRAFT_MARKERS: &[(&str, &str)] = &[
    ("image_before", IMAGE_BEFORE),
    ("image_after", IMAGE_AFTER),
    ("read_note", READ_NOTE),
    ("fenced_after", FENCED_AFTER),
    ("missing_after", MISSING_AFTER),
    ("consecutive_after", CONSECUTIVE_AFTER),
    ("apostrophe_image_after", APOSTROPHE_IMAGE_AFTER),
    ("apostrophe_note_after", APOSTROPHE_NOTE_AFTER),
    ("apostrophe_fenced_after", APOSTROPHE_FENCED_AFTER),
    ("photo_name", PHOTO_NAME),
    ("note_name", NOTE_NAME),
    ("missing_name", MISSING_NAME),
    ("note_payload", "ADE-1206 payload"),
    ("photo_bytes", PNG),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum CheckoutKind {
    /// Linked Git worktree under `<projects_root>/.worktrees/<key>/attachments`.
    LinkedWorktree,
    /// Registered project checkout whose folder name carries an apostrophe and a space.
    ApostropheProject,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriterForm {
    /// `photo = true, path_only = false`: raw absolute path (matching Claude Code).
    RawImage,
    /// `photo = false, path_only = false`: shell single-quoted path (`'\''` escapes `'`).
    QuotedFile,
    /// `path_only = true`: backtick-fenced shell single-quoted path.
    FencedPathOnly,
}

/// Exact payload text before the bracketed-paste envelope, matching `Paste::reference` in
/// `crates/ade-core/src/pty/attachments.rs` once `QwenCode` uses the raw image path form.
fn planned_writer_text(path: &str, form: WriterForm) -> String {
    assert!(
        !path.chars().any(char::is_control),
        "attachment path must contain no control characters"
    );
    match form {
        WriterForm::RawImage => path.to_owned(),
        WriterForm::QuotedFile => format!("'{}'", path.replace('\'', "'\\''")),
        WriterForm::FencedPathOnly => {
            let quoted = format!("'{}'", path.replace('\'', "'\\''"));
            let longest = quoted
                .split(|ch| ch != '`')
                .map(str::len)
                .max()
                .unwrap_or(0);
            let fence = "`".repeat(longest + 1);
            format!("{fence}{quoted}{fence}")
        }
    }
}

/// Exact PTY bytes produced by `Paste::reference`: bracketed paste followed by a trailing space.
fn planned_writer_wire(path: &str, form: WriterForm) -> String {
    let text = planned_writer_text(path, form);
    let wire = format!("\x1b[200~{text}\x1b[201~ ");
    assert!(
        wire.len() <= 65_536,
        "attachment paste must fit in the 64 KiB product limit"
    );
    assert!(
        !wire.contains('\r') && !wire.contains('\n'),
        "attachment paste must never contain a line ending"
    );
    wire
}

fn normalize_escaped(text: &str) -> String {
    text.replace("'\\''", "'")
        .replace("\\'", "'")
        .replace("\\ ", " ")
}

fn contains_text(value: &Value, marker: &str) -> bool {
    match value {
        Value::String(text) => {
            text.contains(marker)
                || ((text.contains("\\ ") || text.contains("\\'") || text.contains("'\\''"))
                    && normalize_escaped(text).contains(marker))
        }
        Value::Array(items) => items.iter().any(|item| contains_text(item, marker)),
        Value::Object(fields) => fields.values().any(|item| contains_text(item, marker)),
        _ => false,
    }
}

fn image_count(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(image_count).sum(),
        Value::Object(fields) => {
            usize::from(value["type"] == "image_url")
                + fields.values().map(image_count).sum::<usize>()
        }
        _ => 0,
    }
}

fn messages(request: &Value) -> &[Value] {
    request["messages"].as_array().map_or(&[], Vec::as_slice)
}

/// Chat Completions accepts strings and arrays of typed parts as message content.
fn message_text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == "text")
        .filter_map(|part| part["text"].as_str())
        .collect()
}

fn current_user(request: &Value) -> impl Iterator<Item = &Value> {
    messages(request)
        .iter()
        .rev()
        .take_while(|message| message["role"] != "assistant" && message["role"] != "tool")
        .filter(|message| message["role"] == "user")
        .map(|message| &message["content"])
}

fn user_text_contains(request: &Value, marker: &str) -> bool {
    current_user(request).any(|content| message_text(content).contains(marker))
}

fn path_form_in_text(text: &str, path: &str) -> Option<&'static str> {
    let shell_quoted = format!("'{}'", path.replace('\'', "'\\''"));
    let space_escaped = path.replace(' ', "\\ ");
    let space_and_quote_escaped = path.replace('\'', "\\'").replace(' ', "\\ ");
    let candidates = [
        ("shell_quoted", shell_quoted.as_str()),
        ("space_and_quote_escaped", space_and_quote_escaped.as_str()),
        ("space_escaped", space_escaped.as_str()),
        ("literal", path),
    ];
    candidates
        .into_iter()
        .find_map(|(label, candidate)| text.contains(candidate).then_some(label))
}

fn user_path_form(request: &Value, path: &str) -> Option<&'static str> {
    current_user(request).find_map(|content| path_form_in_text(&message_text(content), path))
}

fn read_advertised(request: &Value) -> bool {
    request["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|tool| {
            let function = &tool["function"];
            tool["type"] == "function"
                && function["name"] == "read_file"
                && function["parameters"]["properties"]["file_path"]["type"] == "string"
        })
}

fn tool_results(request: &Value) -> impl Iterator<Item = &Value> {
    messages(request)
        .iter()
        .filter(|message| message["role"] == "tool" && message["tool_call_id"] == CALL_ID)
}

struct Draft {
    core: Core,
    tab: Value,
    requests: Receiver<Request>,
    checkout: PathBuf,
    note_marker: Option<&'static str>,
    note_path: String,
}

impl Draft {
    fn open(kind: CheckoutKind, note_marker: Option<&'static str>) -> Self {
        assert_eq!(ade_platform::host_os(), ade_platform::HostOs::Linux);
        let vendor = std::env::var_os("ADE_QWEN").expect("the isolated carrier sets ADE_QWEN");
        let mut core = Core::start("qwen", Path::new(&vendor));
        let (project, checkout, cwd_arg, expected_cwd) = match kind {
            CheckoutKind::LinkedWorktree => {
                let project = core.project("qwen-attachment-proof");
                let worktree = core.write(
                    "worktree.create",
                    json!({
                        "project_id": project, "task": "attachments",
                        "branch": {"name": "attachments", "mode": "new"}, "base": {"ref": "main"}
                    }),
                )["worktree"]
                    .clone();
                let checkout = PathBuf::from(worktree["path"].as_str().unwrap());
                assert!(
                    checkout.join(".git").is_file(),
                    "expected a linked Git worktree"
                );
                let cwd_arg = json!({"kind": "worktree", "worktree_id": worktree["id"]});
                let expected_cwd = worktree["path"].clone();
                (project, checkout, cwd_arg, expected_cwd)
            }
            CheckoutKind::ApostropheProject => {
                let project = core.project(APOSTROPHE_PROJECT);
                let checkout = core
                    .root
                    .join(real_client::PROJECTS)
                    .join(APOSTROPHE_PROJECT)
                    .canonicalize()
                    .unwrap();
                assert!(
                    checkout.join(".git").is_dir(),
                    "expected a registered Git project checkout"
                );
                assert!(
                    checkout.to_str().unwrap().contains('\''),
                    "expected an apostrophe in the project checkout path"
                );
                let cwd_arg = json!({"kind": "project"});
                let expected_cwd = json!(checkout.to_str().unwrap());
                (project, checkout, cwd_arg, expected_cwd)
            }
        };

        fs::create_dir_all(checkout.join(".adehq/attachments")).unwrap();
        fs::write(checkout.join(".adehq/.gitignore"), "*\n").unwrap();
        fs::write(checkout.join(PHOTO), STANDARD.decode(PNG).unwrap()).unwrap();
        fs::write(checkout.join(NOTE), NOTE_TEXT).unwrap();
        for relative in [PHOTO, NOTE, MISSING] {
            let ignored = Command::new("git")
                .current_dir(&checkout)
                .env("HOME", core.root.join("home"))
                .args(["check-ignore", "-v", "--", relative])
                .output()
                .unwrap();
            assert!(
                ignored.status.success() && ignored.stdout.starts_with(b".adehq/.gitignore:1:*\t"),
                "{relative} must be ignored by the checkout's .adehq/.gitignore"
            );
        }
        assert!(!checkout.join(MISSING).exists());
        let note_path = checkout.join(NOTE).into_os_string().into_string().unwrap();
        let note_for_observer = note_path.clone();
        let arguments = json!({"file_path": &note_path}).to_string();
        let (send, requests) = mpsc::channel();
        let provider = stand_in::start(MODEL, move |request| {
            let body = &request.body;
            let call = note_marker
                .filter(|&marker| {
                    request.path == CHAT
                        && body["model"] == MODEL
                        && user_text_contains(body, marker)
                        && user_path_form(body, &note_for_observer).is_some()
                        && !contains_text(body, NOTE_TEXT)
                        && read_advertised(body)
                        && tool_results(body).next().is_none()
                })
                .map(|_| {
                    json!({"id": CALL_ID, "index": 0, "type": "function",
                        "function": {"name": "read_file", "arguments": arguments}})
                });
            let _ = send.send(request);
            call
        });

        // Same scratch OpenAI configuration as qwen_real.rs, with a vision-capable model alias.
        let home = core.root.join("home/.qwen");
        fs::create_dir_all(&home).unwrap();
        let settings = json!({
            "$version": 4,
            "security": {"auth": {"selectedType": "openai"}},
            "model": {"name": MODEL, "catalogRefresh": false},
            "modelProviders": {"openai": [{"id": MODEL, "name": "Attachment stand-in",
                "baseUrl": provider, "envKey": "ADE_STAND_IN_KEY"}]},
            "env": {"ADE_STAND_IN_KEY": "not-a-key"},
            "general": {"enableAutoUpdate": false},
            "privacy": {"usageStatisticsEnabled": false},
            "memory": {"enableManagedAutoMemory": false, "enableManagedAutoDream": false},
            "ui": {"hideBanner": true, "hideTips": true, "enableFollowupSuggestions": false}
        });
        fs::write(home.join("settings.json"), settings.to_string()).unwrap();
        let account = core.write(
            "account.register",
            json!({"client": "qwen_code", "path": home, "kind": "api_key"}),
        )["account"]["id"]
            .clone();
        let started = core.write(
            "agent.start",
            json!({
                "project_id": project, "role": {"key": "agent", "title": "Agent"},
                "client": "qwen_code", "account_id": account, "prompt": WARMUP,
                "cwd": cwd_arg,
                "profile": {"permission": "default"}, "size": {"cols": 220, "rows": 42}
            }),
        );
        let tab = started["terminal"]["id"].clone();
        assert_eq!(core.tab(&tab)["cwd"], expected_cwd);
        let mut draft = Self {
            core,
            tab,
            requests,
            checkout,
            note_marker,
            note_path,
        };
        let deadline = Instant::now() + WAIT;
        let mut warmup = false;
        while let Some((request, _)) = draft.receive(deadline, None) {
            if request.path == CHAT && user_text_contains(&request.body, WARMUP) {
                assert_eq!(
                    request.body["model"], MODEL,
                    "expected the vision-capable warm-up route"
                );
                warmup = true;
                break;
            }
        }
        assert!(
            warmup,
            "warm-up must reach Chat Completions\n{}",
            draft.screen()
        );
        draft
            .core
            .until("the real Qwen Code warm-up turn ends", |core| {
                let tab = core.tab(&draft.tab);
                (tab["generation"] == 1
                    && tab["agent"]["session"]["verification"] == "verified"
                    && tab["agent"]["state"] == "waiting_input"
                    && core.screen(&draft.tab).contains(stand_in::ANSWER))
                .then_some(())
            });
        draft
    }

    fn path(&self, relative: &str) -> String {
        self.checkout
            .join(relative)
            .into_os_string()
            .into_string()
            .unwrap()
    }

    /// Sends the exact bytes `Paste::reference` will emit for Qwen Code in one `terminal.input`.
    fn insert_writer(&mut self, path: &str, form: WriterForm) -> String {
        let wire = planned_writer_wire(path, form);
        assert!(
            wire.starts_with("\x1b[200~") && wire.ends_with("\x1b[201~ "),
            "writer bytes must keep the separator space after the paste terminator"
        );
        self.core.types(&self.tab, &wire);
        planned_writer_text(path, form)
    }

    fn screen(&mut self) -> String {
        self.core.screen(&self.tab)
    }

    fn show(&mut self, label: &str, ready: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            while self.receive(Instant::now(), None).is_some() {}
            let screen = self.screen();
            if ready(&screen) {
                println!("{label}:\n{screen}");
                return screen;
            }
            assert!(Instant::now() < deadline, "missing {label}:\n{screen}");
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn receive(&self, deadline: Instant, enter: Option<Instant>) -> Option<(Request, bool)> {
        let request = match self
            .requests
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => panic!("Qwen Code request journal disconnected"),
        };
        let after_enter = enter.is_some_and(|enter| request.received_at >= enter);
        let phase = if after_enter {
            "after Enter"
        } else {
            "before Enter"
        };
        let images = image_count(&request.body);
        let markers: Vec<_> = DRAFT_MARKERS
            .iter()
            .filter_map(|&(label, marker)| contains_text(&request.body, marker).then_some(label))
            .collect();
        println!(
            "Qwen Code {} {phase}: images={images}, draft_markers={markers:?}",
            request.path
        );
        if request.path == CHAT {
            assert!(
                request.body["messages"].is_array(),
                "Chat Completions request must be decoded"
            );
            let model = request.body["model"].as_str();
            let roles: Vec<_> = messages(&request.body)
                .iter()
                .map(|message| message["role"].as_str())
                .collect();
            let tools: Vec<_> = request.body["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tool| tool["function"]["name"].as_str())
                .collect();
            let results = tool_results(&request.body).count();
            println!(
                "Chat model={model:?}, roles={roles:?}, tools={tools:?}, read_advertised={}, matching_tool_results={results}",
                read_advertised(&request.body)
            );
        }
        if !after_enter {
            assert_eq!(images, 0, "Qwen Code sent an image before Enter");
            assert!(
                !contains_text(&request.body, "data:image/"),
                "Qwen Code sent an inline image before Enter"
            );
            assert!(
                markers.is_empty(),
                "Qwen Code sent draft data before Enter: {markers:?}"
            );
        }
        Some((request, after_enter))
    }

    fn still_a_draft(&self) {
        let deadline = Instant::now() + OBSERVE;
        while self.receive(deadline, None).is_some() {}
        println!("No image or draft markers reached the stand-in before Enter");
    }

    fn submit(&mut self, marker: &str) -> (Value, Option<Value>) {
        let enter = Instant::now();
        self.core.types(&self.tab, "\r");
        let mut deadline = enter + WAIT;
        let mut first = None;
        let mut followup = None;
        while let Some((request, after_enter)) = self.receive(deadline, Some(enter)) {
            if !after_enter || request.path != CHAT {
                continue;
            }
            if self.note_marker == Some(marker) && tool_results(&request.body).next().is_some() {
                assert!(
                    first.is_some(),
                    "tool result arrived before the first draft request"
                );
                assert_eq!(
                    request.body["model"], MODEL,
                    "expected the same model for the tool continuation"
                );
                assert_eq!(
                    tool_results(&request.body).count(),
                    1,
                    "one response for {CALL_ID}"
                );
                assert!(
                    followup.is_none(),
                    "multiple Chat continuations carried {CALL_ID}"
                );
                followup = Some(request.body);
                deadline = Instant::now() + OBSERVE;
            } else if contains_text(&request.body, marker) {
                assert!(
                    first.is_none(),
                    "multiple Chat requests carried the draft marker after Enter"
                );
                assert_eq!(
                    request.body["model"], MODEL,
                    "expected the vision-capable draft route"
                );
                assert!(
                    user_text_contains(&request.body, marker),
                    "draft marker must be in the submitted user message"
                );
                let expects_read = self.note_marker == Some(marker)
                    && !contains_text(&request.body, NOTE_TEXT)
                    && user_path_form(&request.body, &self.note_path).is_some()
                    && read_advertised(&request.body);
                first = Some(request.body);
                deadline = Instant::now() + if expects_read { WAIT } else { OBSERVE };
            }
        }
        println!("Qwen Code after Enter:\n{}", self.screen());
        let first = first.expect("one first Chat request with the draft marker after Enter");
        println!("Exactly one first Chat request carried the draft after Enter");
        (first, followup)
    }
}

/// The shared 3x1 fixture can be compared even if the client rewrites its PNG container.
fn check_png_pixels(png: &[u8]) {
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG signature");
    let mut chunks = &png[8..];
    let mut compressed = Vec::new();
    let mut channels = None;
    while !chunks.is_empty() {
        let header = chunks.get(..8).expect("complete PNG chunk header");
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let chunk = chunks.get(..12 + size).expect("complete PNG chunk");
        let data = &chunk[8..8 + size];
        match &header[4..] {
            b"IHDR" => {
                assert_eq!(data.len(), 13);
                assert_eq!(data[..9], [0, 0, 0, 3, 0, 0, 0, 1, 8], "3x1, 8 bit");
                assert_eq!(data[10..], [0, 0, 0], "standard non-interlaced PNG");
                channels = Some(match data[9] {
                    2 => 3,
                    6 => 4,
                    _ => panic!("expected RGB or RGBA fixture PNG"),
                });
            }
            b"IDAT" => compressed.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        chunks = &chunks[chunk.len()..];
    }
    let channels = channels.expect("PNG IHDR");
    let mut row = Vec::new();
    ZlibDecoder::new(compressed.as_slice())
        .take(14)
        .read_to_end(&mut row)
        .unwrap();
    assert_eq!(row.len(), 1 + 3 * channels);
    let filter = row.remove(0);
    assert!(filter <= 4, "PNG filter");
    // In the first row, the PNG filters can use only the reconstructed pixel to the left.
    for col in channels..row.len() {
        let left = row[col - channels];
        let add = match filter {
            1 | 4 => left,
            3 => left / 2,
            _ => 0,
        };
        row[col] = row[col].wrapping_add(add);
    }
    for (pixel, expected) in row.chunks_exact(channels).zip(PIXELS) {
        assert_eq!(pixel[..3], expected, "fixture RGB pixel");
        if channels == 4 {
            assert_eq!(pixel[3], 255, "fixture alpha");
        }
    }
}

fn verify_inline_png(request: &Value) {
    let images: Vec<_> = current_user(request)
        .filter_map(Value::as_array)
        .flatten()
        .filter(|part| part["type"] == "image_url")
        .collect();
    assert_eq!(images.len(), 1, "one image in the submitted user turn");
    let url = images[0]["image_url"]["url"]
        .as_str()
        .expect("Chat Completions image URL");
    let png = url
        .strip_prefix("data:image/png;base64,")
        .unwrap_or_else(|| {
            let header = url.split_once(',').map(|(header, _)| header);
            let mime = header.filter(|header| header.starts_with("data:image/"));
            panic!("expected an inline PNG data URL, observed inline image header {mime:?}");
        });
    let png = STANDARD.decode(png).expect("valid image base64");
    check_png_pixels(&png);
    println!("Chat Completions received a 3x1 PNG with all three fixture pixels");
}

fn verify_note_delivered(request: &Value, continuation: Option<&Value>, note_path: &str) {
    if contains_text(request, NOTE_TEXT) {
        assert!(continuation.is_none());
        println!(
            "The first request contained all {} UTF-8 bytes of the note",
            NOTE_TEXT.len()
        );
    } else {
        let form = user_path_form(request, note_path).unwrap_or_else(|| {
            let observed: Vec<_> = current_user(request).map(message_text).collect();
            panic!(
                "the first request did not preserve the intact note path {note_path:?}; observed user text: {observed:?}"
            );
        });
        println!("The first request identified the note path as form={form}");
        assert!(
            read_advertised(request),
            "Qwen Code must advertise read_file(file_path)"
        );
        let continuation =
            continuation.expect("Qwen Code's Chat continuation with the read_file result");
        let result = tool_results(continuation)
            .next()
            .expect("matching tool message");
        let text = message_text(&result["content"]);
        assert_eq!(
            text, NOTE_TEXT,
            "the tool message must contain the complete UTF-8 fixture"
        );
        println!(
            "Chat Completions received all {} UTF-8 bytes in role=tool for {CALL_ID}",
            NOTE_TEXT.len()
        );
    }
}

fn image_chip(screen: &str) -> bool {
    screen
        .split_whitespace()
        .any(|word| word.starts_with("[clipboard-") && word.ends_with(".png]"))
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn ignored_png_is_in_the_qwen_draft_and_on_the_wire_after_enter() {
    println!("Through the real ADE core: Qwen Code ignored PNG with exact writer bytes");
    let mut draft = Draft::open(CheckoutKind::LinkedWorktree, None);
    draft.core.types(&draft.tab, &format!("{IMAGE_BEFORE} "));
    draft.show("words before the image paste", |screen| {
        screen.contains(IMAGE_BEFORE)
    });
    let photo = draft.path(PHOTO);
    let text = draft.insert_writer(&photo, WriterForm::RawImage);
    assert_eq!(text, photo);
    draft.show("image chip after exact raw PNG writer bytes", image_chip);
    draft.core.types(&draft.tab, IMAGE_AFTER);
    draft.show("image chip and both draft markers", |screen| {
        image_chip(screen) && screen.contains(IMAGE_BEFORE) && screen.contains(IMAGE_AFTER)
    });
    draft.still_a_draft();

    let (request, _) = draft.submit(IMAGE_AFTER);
    assert!(
        user_text_contains(&request, IMAGE_BEFORE),
        "earlier draft words survive the image paste"
    );
    verify_inline_png(&request);
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn quoted_ignored_note_is_read_by_qwen_after_enter() {
    println!("Through the real ADE core: Qwen Code quoted note with exact writer bytes");
    let mut draft = Draft::open(CheckoutKind::LinkedWorktree, Some(READ_NOTE));
    let note = draft.path(NOTE);
    let quoted = draft.insert_writer(&note, WriterForm::QuotedFile);
    assert_eq!(quoted, format!("'{note}'"));
    draft.core.types(&draft.tab, READ_NOTE);
    draft.show("Qwen note reference and draft words", |screen| {
        path_form_in_text(screen, &note).is_some() && screen.contains(READ_NOTE)
    });
    draft.still_a_draft();

    let (request, continuation) = draft.submit(READ_NOTE);
    assert_eq!(image_count(&request), 0);
    verify_note_delivered(&request, continuation.as_ref(), &note);
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn fenced_path_only_png_stays_text_after_enter() {
    println!("Through the real ADE core: Qwen Code fenced path-only PNG with exact writer bytes");
    let mut draft = Draft::open(CheckoutKind::LinkedWorktree, None);
    let photo = draft.path(PHOTO);
    let fenced = draft.insert_writer(&photo, WriterForm::FencedPathOnly);
    assert_eq!(fenced, format!("`'{photo}'`"));
    draft.core.types(&draft.tab, FENCED_AFTER);
    let screen = draft.show("fenced PNG path-only and draft words", |screen| {
        screen.contains(&fenced) && screen.contains(FENCED_AFTER)
    });
    assert!(
        !image_chip(&screen),
        "fenced path-only PNG must not become an image chip:\n{screen}"
    );
    draft.still_a_draft();

    let (request, _) = draft.submit(FENCED_AFTER);
    assert!(
        user_text_contains(&request, &fenced),
        "the fenced path-only PNG must reach Chat as literal user text"
    );
    assert_eq!(
        image_count(&request),
        0,
        "fenced path-only must send no image"
    );
    assert!(
        !contains_text(&request, "data:image/"),
        "fenced path-only must send no inline image"
    );
    println!("Chat Completions received the fenced path-only PNG as literal text");
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn missing_png_path_stays_text_after_enter() {
    println!("Through the real ADE core: Qwen Code missing PNG path with exact writer bytes");
    let mut draft = Draft::open(CheckoutKind::LinkedWorktree, None);
    let missing = draft.path(MISSING);
    draft.insert_writer(&missing, WriterForm::RawImage);
    draft.core.types(&draft.tab, MISSING_AFTER);
    let screen = draft.show("missing PNG path and draft words", |screen| {
        screen.contains(&missing) && screen.contains(MISSING_AFTER)
    });
    assert!(
        !image_chip(&screen),
        "missing path became an attachment:\n{screen}"
    );
    draft.still_a_draft();

    let (request, _) = draft.submit(MISSING_AFTER);
    assert!(
        user_text_contains(&request, &missing),
        "the absent PNG path must reach Chat as user text"
    );
    assert_eq!(image_count(&request), 0, "an absent PNG supplies no image");
    assert!(
        !contains_text(&request, "data:image/"),
        "an absent PNG supplies no inline image"
    );
    println!("Chat Completions received the missing PNG path as text");
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn consecutive_png_and_note_reach_model_after_enter() {
    println!("Through the real ADE core: Qwen Code consecutive raw PNG and quoted note");
    let mut draft = Draft::open(CheckoutKind::LinkedWorktree, Some(CONSECUTIVE_AFTER));
    let photo = draft.path(PHOTO);
    let note = draft.path(NOTE);
    // Emit both exact writer pastes back-to-back without waiting for the TUI between them.
    draft.insert_writer(&photo, WriterForm::RawImage);
    draft.insert_writer(&note, WriterForm::QuotedFile);
    draft.core.types(&draft.tab, CONSECUTIVE_AFTER);
    draft.show("both consecutive insertions and draft marker", |screen| {
        image_chip(screen)
            && path_form_in_text(screen, &note).is_some()
            && screen.contains(CONSECUTIVE_AFTER)
    });
    draft.still_a_draft();

    let (request, continuation) = draft.submit(CONSECUTIVE_AFTER);
    verify_inline_png(&request);
    verify_note_delivered(&request, continuation.as_ref(), &note);
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn apostrophe_path_raw_png_reaches_model_after_enter() {
    println!("Through the real ADE core: Qwen Code apostrophe path raw PNG");
    let mut draft = Draft::open(CheckoutKind::ApostropheProject, None);
    let photo = draft.path(PHOTO);
    assert!(photo.contains('\''), "expected apostrophe in {photo}");
    let text = draft.insert_writer(&photo, WriterForm::RawImage);
    assert_eq!(text, photo);
    draft.show(
        "image chip after exact raw PNG writer bytes with apostrophe",
        image_chip,
    );
    draft.core.types(&draft.tab, APOSTROPHE_IMAGE_AFTER);
    draft.show("apostrophe image chip and draft marker", |screen| {
        image_chip(screen) && screen.contains(APOSTROPHE_IMAGE_AFTER)
    });
    draft.still_a_draft();

    let (request, _) = draft.submit(APOSTROPHE_IMAGE_AFTER);
    verify_inline_png(&request);
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn apostrophe_path_quoted_note_is_read_by_qwen_after_enter() {
    println!("Through the real ADE core: Qwen Code apostrophe path quoted note");
    let mut draft = Draft::open(CheckoutKind::ApostropheProject, Some(APOSTROPHE_NOTE_AFTER));
    let note = draft.path(NOTE);
    assert!(note.contains('\''), "expected apostrophe in {note}");
    let quoted = draft.insert_writer(&note, WriterForm::QuotedFile);
    assert!(
        quoted.contains("'\\''"),
        "expected shell apostrophe escaping in {quoted}"
    );
    draft.core.types(&draft.tab, APOSTROPHE_NOTE_AFTER);
    draft.show("apostrophe note reference and draft marker", |screen| {
        path_form_in_text(screen, &note).is_some() && screen.contains(APOSTROPHE_NOTE_AFTER)
    });
    draft.still_a_draft();

    let (request, continuation) = draft.submit(APOSTROPHE_NOTE_AFTER);
    assert_eq!(image_count(&request), 0);
    verify_note_delivered(&request, continuation.as_ref(), &note);
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn apostrophe_path_fenced_png_stays_text_after_enter() {
    println!("Through the real ADE core: Qwen Code apostrophe path fenced path-only PNG");
    let mut draft = Draft::open(CheckoutKind::ApostropheProject, None);
    let photo = draft.path(PHOTO);
    assert!(photo.contains('\''), "expected apostrophe in {photo}");
    let fenced = draft.insert_writer(&photo, WriterForm::FencedPathOnly);
    assert!(
        fenced.starts_with("`'") && fenced.ends_with("'`") && fenced.contains("'\\''"),
        "expected backtick-fenced shell-quoted apostrophe path in {fenced}"
    );
    draft.core.types(&draft.tab, APOSTROPHE_FENCED_AFTER);
    let screen = draft.show("apostrophe fenced PNG and draft marker", |screen| {
        screen.contains(&fenced) && screen.contains(APOSTROPHE_FENCED_AFTER)
    });
    assert!(
        !image_chip(&screen),
        "fenced apostrophe PNG must not become an image chip:\n{screen}"
    );
    draft.still_a_draft();

    let (request, _) = draft.submit(APOSTROPHE_FENCED_AFTER);
    assert!(
        user_text_contains(&request, &fenced),
        "the fenced apostrophe PNG path must reach Chat as literal user text"
    );
    assert_eq!(
        image_count(&request),
        0,
        "fenced path-only must send no image"
    );
    assert!(
        !contains_text(&request, "data:image/"),
        "fenced path-only must send no inline image"
    );
    println!("Chat Completions received the fenced apostrophe PNG path as literal text");
}
