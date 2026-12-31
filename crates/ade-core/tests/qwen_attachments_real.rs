//! ADE-1206: the official Qwen Code TUI through the real core and terminal IPC on Linux.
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
const NOTE: &str = ".adehq/attachments/ade1206 заметка.txt";
const NOTE_TEXT: &str = "ADE-1206 payload\nСтрока с пробелами и Unicode.";
const MISSING: &str = ".adehq/attachments/ade1206 пропуск.png";
const VISIBLE: &str = "ade1206-visible.txt";
const QUERY: &str = "@ade1206";
const WARMUP: &str = "ADE-1206 Qwen warm-up";
const IMAGE_BEFORE: &str = "ADE1206_QWEN_IMAGE_BEFORE";
const IMAGE_AFTER: &str = "ADE1206_QWEN_IMAGE_AFTER";
const READ_NOTE: &str = "ADE1206_QWEN_READ_NOTE";
const MISSING_AFTER: &str = "ADE1206_QWEN_MISSING_AFTER";
const CALL_ID: &str = "call_ade1206_qwen_read";
const WAIT: Duration = Duration::from_secs(30);
const OBSERVE: Duration = Duration::from_secs(1);
const DRAFT_MARKERS: &[(&str, &str)] = &[
    ("image_before", IMAGE_BEFORE),
    ("image_after", IMAGE_AFTER),
    ("read_note", READ_NOTE),
    ("missing_after", MISSING_AFTER),
    ("completion_query", QUERY),
    ("completion_control", VISIBLE),
    ("photo_name", "ade1206 фото.png"),
    ("note_name", "ade1206 заметка.txt"),
    ("missing_name", "ade1206 пропуск.png"),
    ("note_payload", "ADE-1206 payload"),
    ("photo_bytes", PNG),
];

fn contains_text(value: &Value, marker: &str) -> bool {
    match value {
        Value::String(text) => {
            text.contains(marker)
                || (text.contains("\\ ") && text.replace("\\ ", " ").contains(marker))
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
}

fn commit_completion_control(checkout: &Path, home: &Path) {
    fs::write(checkout.join(VISIBLE), "completion control\n").unwrap();
    for args in [
        &["add", "--", VISIBLE][..],
        &[
            "commit",
            "--quiet",
            "--only",
            "--message=Completion control",
            "--",
            VISIBLE,
        ],
    ] {
        let status = Command::new("git")
            .current_dir(checkout)
            .env("HOME", home)
            .args([
                "-c",
                "user.name=Owner",
                "-c",
                "user.email=owner@example.invalid",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

impl Draft {
    fn open(read_note: bool, completion: bool) -> Self {
        assert_eq!(ade_platform::host_os(), ade_platform::HostOs::Linux);
        let vendor = std::env::var_os("ADE_QWEN").expect("the isolated carrier sets ADE_QWEN");
        let mut core = Core::start("qwen", Path::new(&vendor));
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
        fs::create_dir_all(checkout.join(".adehq/attachments")).unwrap();
        fs::write(checkout.join(".adehq/.gitignore"), "*\n").unwrap();
        fs::write(checkout.join(PHOTO), STANDARD.decode(PNG).unwrap()).unwrap();
        fs::write(checkout.join(NOTE), NOTE_TEXT).unwrap();
        if completion {
            commit_completion_control(&checkout, &core.root.join("home"));
        }
        for relative in [PHOTO, NOTE, MISSING] {
            let ignored = Command::new("git")
                .current_dir(&checkout)
                .env("HOME", core.root.join("home"))
                .args(["check-ignore", "-v", "--", relative])
                .output()
                .unwrap();
            assert!(
                ignored.status.success() && ignored.stdout.starts_with(b".adehq/.gitignore:1:*\t"),
                "{relative} must be ignored by the worktree's .adehq/.gitignore"
            );
        }
        assert!(!checkout.join(MISSING).exists());
        let note = checkout.join(NOTE).into_os_string().into_string().unwrap();
        let quoted = format!("'{note}'");
        let arguments = json!({"file_path": note}).to_string();
        let (send, requests) = mpsc::channel();
        let provider = stand_in::start(MODEL, move |request| {
            let body = &request.body;
            let call = (read_note
                && request.path == CHAT
                && body["model"] == MODEL
                && user_text_contains(body, READ_NOTE)
                && user_text_contains(body, &quoted)
                && read_advertised(body)
                && tool_results(body).next().is_none())
            .then(|| {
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
                "cwd": {"kind": "worktree", "worktree_id": worktree["id"]},
                "profile": {"permission": "default"}, "size": {"cols": 180, "rows": 42}
            }),
        );
        let tab = started["terminal"]["id"].clone();
        assert_eq!(core.tab(&tab)["cwd"], worktree["path"]);
        let mut draft = Self {
            core,
            tab,
            requests,
            checkout,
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

    fn paste(&mut self, text: &str) {
        self.core
            .types(&self.tab, &format!("\x1b[200~{text}\x1b[201~"));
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
            if marker == READ_NOTE && tool_results(&request.body).next().is_some() {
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
                let expects_read = marker == READ_NOTE && read_advertised(&request.body);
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

fn image_chip(screen: &str) -> bool {
    screen
        .split_whitespace()
        .any(|word| word.starts_with("clipboard-") && word.ends_with(".png"))
}

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn ignored_png_is_in_the_qwen_draft_and_on_the_wire_after_enter() {
    println!("Through the real ADE core: Qwen Code ignored PNG paste");
    let mut draft = Draft::open(false, false);
    draft.paste(&format!("{IMAGE_BEFORE} "));
    draft.show("words before the image paste", |screen| {
        screen.contains(IMAGE_BEFORE)
    });
    let photo = draft.path(PHOTO);
    draft.paste(&format!("{photo} "));
    draft.paste(&format!(" {IMAGE_AFTER}"));
    draft.show("image chip and both draft markers", |screen| {
        image_chip(screen) && screen.contains(IMAGE_BEFORE) && screen.contains(IMAGE_AFTER)
    });
    draft.still_a_draft();

    let (request, _) = draft.submit(IMAGE_AFTER);
    assert!(
        user_text_contains(&request, IMAGE_BEFORE),
        "earlier draft words survive the image paste"
    );
    let images: Vec<_> = current_user(&request)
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

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn quoted_ignored_note_is_read_by_qwen_after_enter() {
    println!("Through the real ADE core: Qwen Code read_file of an ignored UTF-8 note");
    let mut draft = Draft::open(true, false);
    let note = draft.path(NOTE);
    let quoted = format!("'{note}'");
    draft.paste(&format!("{quoted} "));
    draft.paste(&format!(" {READ_NOTE}"));
    draft.show("quoted note path and draft words", |screen| {
        screen.contains(&quoted) && screen.contains(READ_NOTE)
    });
    draft.still_a_draft();

    let (request, continuation) = draft.submit(READ_NOTE);
    assert!(
        user_text_contains(&request, &quoted),
        "submitted user text contains the quoted path"
    );
    assert!(
        !contains_text(&request, NOTE_TEXT),
        "the first request supplies the path alone"
    );
    assert_eq!(image_count(&request), 0);
    assert!(
        read_advertised(&request),
        "Qwen Code must advertise read_file(file_path)"
    );
    let continuation =
        continuation.expect("Qwen Code's Chat continuation with the read_file result");
    let result = tool_results(&continuation)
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

#[test]
#[ignore = "needs the two official Qwen Code builds and the ADE-1206 hosted carrier"]
fn missing_png_path_stays_text_after_enter() {
    println!("Through the real ADE core: Qwen Code missing PNG path");
    let mut draft = Draft::open(false, false);
    let missing = draft.path(MISSING);
    draft.paste(&format!("{missing} "));
    draft.paste(&format!(" {MISSING_AFTER}"));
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
fn file_completion_reports_whether_ignored_files_are_offered() {
    println!("Through the real ADE core: Qwen Code @ completion of ignored paths");
    let mut draft = Draft::open(false, true);
    let ignored = Command::new("git")
        .current_dir(&draft.checkout)
        .env("HOME", draft.core.root.join("home"))
        .args(["check-ignore", "-q", "--", VISIBLE])
        .status()
        .unwrap();
    assert_eq!(
        ignored.code(),
        Some(1),
        "the completion control must be unignored"
    );
    for key in QUERY.chars() {
        draft.core.types(&draft.tab, &key.to_string());
        thread::sleep(Duration::from_millis(100));
    }
    draft.show("typed query and unignored completion control", |screen| {
        screen.contains(QUERY) && screen.contains(VISIBLE)
    });
    draft.still_a_draft();
    let screen = draft.screen();
    println!("Qwen Code completion after the search settled:\n{screen}");
    assert!(
        screen.contains(QUERY) && screen.contains(VISIBLE),
        "the completion control must remain visible"
    );
    let labels = screen.replace("\\ ", " ");
    println!(
        "Ignored note offered: {}",
        labels.contains("ade1206 заметка.txt")
    );
    println!(
        "Ignored PNG offered: {}",
        labels.contains("ade1206 фото.png")
    );
    while draft.receive(Instant::now(), None).is_some() {}
}
