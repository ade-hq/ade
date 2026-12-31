//! ADE-1206: official OpenCode 2 TUI, real ADE IPC and PTY, loopback model provider.
#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::ZlibDecoder;
use serde_json::{Value, json};

#[path = "fixtures/real_client.rs"]
mod real_client;
#[path = "fixtures/opencode_attachments_stand_in.rs"]
mod stand_in;
use real_client::Core;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAAEklEQVR4nGN4LuMvfzTCyPMqABMiA98JNQ7jAAAAAElFTkSuQmCC";
const PIXELS: [[u8; 3]; 3] = [[231, 28, 79], [31, 197, 88], [50, 73, 213]];
const PHOTO: &str = ".adehq/attachments/ade1206 фото.png";
const NOTE: &str = ".adehq/attachments/ade1206 заметка.txt";
const NOTE_TEXT: &str = "ADE-1206 payload\nСтрока с пробелами и Unicode.";
const MISSING: &str = ".adehq/attachments/ade1206 пропуск.png";
const VISIBLE: &str = "ade1206-visible.txt";
const QUERY: &str = "@ade1206";
const WARMUP: &str = "ADE-1206 OpenCode warm-up";
const IMAGE_BEFORE: &str = "ADE1206_OPENCODE_IMAGE_BEFORE";
const IMAGE_AFTER: &str = "ADE1206_OPENCODE_IMAGE_AFTER";
const READ_NOTE: &str = "ADE1206_OPENCODE_READ_NOTE";
const MISSING_AFTER: &str = "ADE1206_OPENCODE_MISSING_AFTER";
const CALL_ID: &str = "call_ade1206_opencode_read";
const MODEL: &str = "proof";
const WAIT: Duration = Duration::from_secs(30);
const OBSERVE: Duration = Duration::from_secs(1);
const DRAFT_MARKERS: &[&str] = &[
    IMAGE_BEFORE,
    IMAGE_AFTER,
    READ_NOTE,
    MISSING_AFTER,
    PHOTO,
    NOTE,
    MISSING,
    "ADE-1206 payload",
    "Строка с пробелами и Unicode.",
    "ade1206",
    PNG,
];

fn array(value: &Value) -> impl DoubleEndedIterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn message_text(content: &Value) -> impl Iterator<Item = &str> {
    content.as_str().into_iter().chain(
        array(content)
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str()),
    )
}

fn latest_user(request: &Value) -> Option<&Value> {
    array(&request["messages"])
        .rfind(|message| message["role"] == "user")
        .map(|message| &message["content"])
}

fn user_has(request: &Value, marker: &str) -> bool {
    latest_user(request)
        .is_some_and(|content| message_text(content).any(|text| text.contains(marker)))
}

fn matching_result(request: &Value) -> Option<&Value> {
    array(&request["messages"])
        .find(|message| message["role"] == "tool" && message["tool_call_id"] == CALL_ID)
}

fn read_advertised(request: &Value) -> bool {
    array(&request["tools"]).any(|tool| {
        let function = &tool["function"];
        tool["type"] == "function"
            && function["name"] == "read"
            && function["parameters"]["properties"]["path"]["type"] == "string"
    })
}

fn contains_text(value: &Value, marker: &str) -> bool {
    match value {
        Value::String(text) => text.contains(marker),
        Value::Array(values) => values.iter().any(|value| contains_text(value, marker)),
        Value::Object(values) => values.values().any(|value| contains_text(value, marker)),
        _ => false,
    }
}

fn images(request: &Value) -> impl Iterator<Item = &Value> {
    array(&request["messages"]).flat_map(|message| {
        array(&message["content"]).filter(|part| {
            matches!(
                part["type"].as_str(),
                Some("image_url" | "input_image" | "image")
            ) || contains_text(part, "data:image/")
        })
    })
}

fn title_request(request: &Value) -> bool {
    contains_text(&request["messages"][0], "You name conversations")
}

fn print_user_content(request: &Value) {
    let Some(content) = latest_user(request) else {
        return;
    };
    for text in message_text(content) {
        println!("  latest user text: {text:?}");
    }
    for part in array(content).filter(|part| part["type"] != "text") {
        let image = part["image_url"]["url"].as_str();
        let image_kind = image.map(|url| {
            if let Some((mime, data)) = url
                .split_once(',')
                .filter(|(mime, _)| mime.starts_with("data:"))
            {
                format!("{mime}, {} encoded bytes", data.len())
            } else {
                "external or unrecognized image reference".to_owned()
            }
        });
        println!(
            "  latest user part: type={}, image={image_kind:?}",
            part["type"]
        );
    }
}

struct Draft {
    core: Core,
    tab: Value,
    checkout: PathBuf,
    requests: mpsc::Receiver<(Instant, Value)>,
    enter: Arc<OnceLock<Instant>>,
    _provider: stand_in::Provider,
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
    fn open(completion: bool) -> Self {
        let vendor = std::env::var_os("ADE_OPENCODE").expect("the carrier supplies OpenCode");
        let mut core = Core::start("opencode2", Path::new(&vendor));
        let project = core.project("opencode-attachment-proof");
        let worktree = core.write(
            "worktree.create",
            json!({
                "project_id": project, "task": "attachments",
                "branch": {"name": "attachments", "mode": "new"}, "base": {"ref": "main"}
            }),
        )["worktree"]
            .clone();
        let checkout = PathBuf::from(worktree["path"].as_str().unwrap());
        assert!(checkout.join(".git").is_file(), "a linked Git worktree");
        fs::create_dir_all(checkout.join(".adehq/attachments")).unwrap();
        fs::write(checkout.join(".adehq/.gitignore"), "*\n").unwrap();
        fs::write(checkout.join(PHOTO), STANDARD.decode(PNG).unwrap()).unwrap();
        fs::write(checkout.join(NOTE), NOTE_TEXT).unwrap();
        if completion {
            commit_completion_control(&checkout, &core.root.join("home"));
        }
        for path in [PHOTO, NOTE] {
            let ignored = Command::new("git")
                .current_dir(&checkout)
                .args(["check-ignore", "-v", "--", path])
                .output()
                .unwrap();
            assert!(
                ignored.status.success() && ignored.stdout.starts_with(b".adehq/.gitignore:1:*\t"),
                "{path} must be ignored by .adehq/.gitignore"
            );
            println!("Git ignores {path} via .adehq/.gitignore");
        }
        assert!(
            !checkout.join(MISSING).exists(),
            "the missing PNG fixture is absent"
        );

        let (send, requests) = mpsc::channel();
        let enter = Arc::<OnceLock<Instant>>::default();
        let submitted_at = Arc::clone(&enter);
        let note = checkout.join(NOTE).into_os_string().into_string().unwrap();
        let quoted = format!("'{note}'");
        let provider = stand_in::Provider::start(move |at, body| {
            let _ = send.send((at, body.clone()));
            let can_read = submitted_at.get().is_some_and(|enter| at >= *enter)
                && !title_request(body)
                && matching_result(body).is_none()
                && user_has(body, READ_NOTE)
                && user_has(body, &quoted)
                && read_advertised(body);
            can_read.then(|| {
                println!("Stand-in replies with OpenCode's read(path) tool call {CALL_ID}");
                json!({
                    "id": CALL_ID, "type": "function",
                    "function": {"name": "read", "arguments": json!({"path": note}).to_string()},
                })
            })
        });

        let account = core.write(
            "account.create",
            json!({
                "client": "open_code2", "label": "Attachment stand-in", "kind": "subscription"
            }),
        );
        let account = &account["account"];
        let settings = Path::new(account["home"]["path"].as_str().unwrap()).join("config/opencode");
        fs::create_dir_all(&settings).unwrap();
        fs::write(settings.join("opencode.json"), json!({
            "model": "standin/proof",
            "providers": {
                "standin": {
                    "name": "Attachment stand-in",
                    "package": "@opencode/ai/providers/openai-compatible",
                    "settings": {"baseURL": provider.base_url()},
                    "models": {
                        "proof": {
                            "capabilities": {"tools": true, "input": ["text", "image"], "output": ["text"]},
                            "limit": {"context": 200_000, "output": 8_000}
                        }
                    }
                }
            }
        }).to_string()).unwrap();
        let started = core.write(
            "agent.start",
            json!({
                "project_id": project, "role": {"key": "agent", "title": "Agent"},
                "client": "open_code2", "account_id": account["id"], "prompt": WARMUP,
                "cwd": {"kind": "worktree", "worktree_id": worktree["id"]},
                "profile": {"permission": "default"}, "size": {"cols": 180, "rows": 42}
            }),
        );
        let tab = started["terminal"]["id"].clone();
        assert_eq!(core.tab(&tab)["cwd"], worktree["path"], "real PTY worktree");
        let mut draft = Self {
            core,
            tab,
            checkout,
            requests,
            enter,
            _provider: provider,
        };
        let deadline = Instant::now() + WAIT;
        loop {
            let request = draft.request(deadline).unwrap_or_else(|| {
                panic!(
                    "no warm-up request through OpenCode:\n{}",
                    draft.core.screen(&draft.tab)
                )
            });
            if user_has(&request, WARMUP) && !title_request(&request) {
                break;
            }
        }
        draft
            .core
            .until("OpenCode returns to the prompt after the warm-up", |core| {
                let agent = &core.tab(&draft.tab)["agent"];
                (agent["state"] == "waiting_input"
                    && agent["idle_confirmed_at"].is_string()
                    && agent["session"]["verification"] == "verified")
                    .then_some(())
            });
        draft
    }

    fn request(&self, deadline: Instant) -> Option<Value> {
        let (at, request) = match self
            .requests
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(entry) => entry,
            Err(mpsc::RecvTimeoutError::Timeout) => return None,
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("provider journal disconnected"),
        };
        let after_enter = self.enter.get().is_some_and(|enter| at >= *enter);
        let phase = if after_enter {
            "after Enter"
        } else {
            "before Enter"
        };
        let markers: Vec<_> = DRAFT_MARKERS
            .iter()
            .copied()
            .filter(|marker| contains_text(&request, marker))
            .collect();
        let image_count = images(&request).count();
        let tools: Vec<_> = array(&request["tools"])
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect();
        println!(
            "Chat Completions {phase}: model={}, title={}, images={image_count}, draft markers={markers:?}, read schema={}, tools={tools:?}",
            request["model"],
            title_request(&request),
            read_advertised(&request)
        );
        print_user_content(&request);
        for message in array(&request["messages"]).filter(|message| message["role"] == "tool") {
            println!(
                "  client tool result: id={}, content={}",
                message["tool_call_id"], message["content"]
            );
        }
        assert_eq!(
            request["model"], MODEL,
            "the fixture model receives the request"
        );
        if !after_enter {
            assert!(
                image_count == 0 && markers.is_empty(),
                "OpenCode sent draft content before Enter"
            );
        }
        Some(request)
    }

    fn absolute(&self, relative: &str) -> String {
        self.checkout
            .join(relative)
            .into_os_string()
            .into_string()
            .unwrap()
    }

    fn types(&mut self, keys: &str) {
        self.core.types(&self.tab, keys);
    }

    fn paste(&mut self, text: &str) {
        self.types(&format!("\x1b[200~{text}\x1b[201~"));
    }

    fn show(&mut self, label: &str, words: &[&str]) {
        let deadline = Instant::now() + WAIT;
        loop {
            while self.request(Instant::now()).is_some() {}
            let screen = self.core.screen(&self.tab);
            if words.iter().all(|word| screen.contains(word)) {
                println!("{label}:\n{screen}");
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{label}: missing {words:?}\n{screen}"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn still_a_draft(&self) {
        let deadline = Instant::now() + OBSERVE;
        while self.request(deadline).is_some() {}
        println!("No draft marker or image reached Chat Completions before Enter");
    }

    fn submit(&mut self, marker: &str, wait_for_read: bool) -> (Value, Option<Value>) {
        let enter = Instant::now();
        self.enter.set(enter).unwrap();
        self.types("\r");
        let mut deadline = enter + WAIT;
        let mut first = None;
        let mut result = None;
        while let Some(request) = self.request(deadline) {
            if wait_for_read && matching_result(&request).is_some() {
                assert!(
                    first.is_some(),
                    "tool continuation before its first request"
                );
                assert!(
                    result.replace(request).is_none(),
                    "duplicate {CALL_ID} continuation"
                );
                deadline = Instant::now() + OBSERVE;
            } else if user_has(&request, marker) {
                assert!(
                    first.replace(request).is_none(),
                    "duplicate first request with draft marker"
                );
                deadline = Instant::now() + if wait_for_read { WAIT } else { OBSERVE };
            } else {
                assert!(
                    !contains_text(&request, marker),
                    "draft marker outside latest user turn"
                );
            }
        }
        println!("Screen after one Enter:\n{}", self.core.screen(&self.tab));
        (
            first.expect("one first request with the submitted user marker"),
            result,
        )
    }
}

// Same fixture and first-row PNG reconstruction as the proved Codex carrier.
fn assert_fixture_png(bytes: &[u8]) {
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG signature");
    let mut chunks = &bytes[8..];
    let mut compressed = Vec::new();
    let mut channels = None;
    let mut ended = false;
    while !chunks.is_empty() {
        assert!(chunks.len() >= 12, "complete PNG chunk header and CRC");
        let len = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        assert!(len <= chunks.len() - 12, "complete PNG chunk body");
        let data = &chunks[8..8 + len];
        match &chunks[4..8] {
            b"IHDR" => {
                assert_eq!(data.len(), 13, "IHDR length");
                assert!(data.starts_with(&[0, 0, 0, 3, 0, 0, 0, 1, 8]), "3x1, 8 bit");
                assert!(data[10..] == [0, 0, 0], "standard methods and no interlace");
                channels = Some(match data[9] {
                    2 => 3,
                    6 => 4,
                    other => panic!("unexpected fixture PNG color type {other}"),
                });
            }
            b"IDAT" => compressed.extend_from_slice(data),
            b"IEND" => {
                ended = true;
                break;
            }
            _ => {}
        }
        chunks = &chunks[12 + len..];
    }
    assert!(ended, "PNG IEND");
    let channels = channels.expect("PNG IHDR");
    let mut row = Vec::new();
    ZlibDecoder::new(compressed.as_slice())
        .take(14)
        .read_to_end(&mut row)
        .unwrap();
    assert_eq!(row.len(), 1 + 3 * channels, "one reconstructed row");
    let filter = row.remove(0);
    assert!(filter <= 4, "PNG filter");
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
            assert_eq!(pixel[3], 255, "fixture alpha channel");
        }
    }
}

fn has_full_note(text: &str) -> bool {
    let note: Vec<_> = NOTE_TEXT.lines().collect();
    let lines: Vec<_> = text.lines().collect();
    lines.windows(note.len()).any(|window| {
        window
            .iter()
            .zip(&note)
            .enumerate()
            .all(|(index, (line, expected))| {
                let number = index + 1;
                *line == *expected
                    || line.strip_prefix(&format!("{number}: ")) == Some(*expected)
                    || line.strip_prefix(&format!("{number}\t")) == Some(*expected)
            })
    })
}

#[test]
#[ignore = "needs the official OpenCode build and the ADE-1206 hosted carrier"]
fn ignored_png_reaches_chat_completions_after_enter() {
    println!("Through the real ADE core: OpenCode ignored PNG paste");
    let mut draft = Draft::open(false);
    draft.types(&format!("{IMAGE_BEFORE} "));
    draft.show("Existing draft prefix", &[IMAGE_BEFORE]);
    let photo = draft.absolute(PHOTO);
    draft.paste(&photo);
    draft.types(&format!(" {IMAGE_AFTER}"));
    draft.show("Image draft before Enter", &[IMAGE_BEFORE, IMAGE_AFTER]);
    draft.still_a_draft();

    let (request, _) = draft.submit(IMAGE_AFTER, false);
    assert!(
        user_has(&request, IMAGE_BEFORE),
        "paste preserves existing draft text"
    );
    let parts = latest_user(&request).unwrap();
    let attachments: Vec<_> = array(parts)
        .filter(|part| part["type"] == "image_url")
        .collect();
    assert_eq!(
        images(&request).count(),
        1,
        "exactly one image in the request"
    );
    assert_eq!(
        attachments.len(),
        1,
        "the submitted user turn carries the image"
    );
    let url = attachments[0]["image_url"]["url"]
        .as_str()
        .expect("image URL");
    let encoded = url
        .strip_prefix("data:image/png;base64,")
        .expect("inline PNG data URL");
    assert_fixture_png(&STANDARD.decode(encoded).expect("valid PNG base64"));
    println!("Chat Completions received a 3x1 PNG with all three fixture pixels");
}

#[test]
#[ignore = "needs the official OpenCode build and the ADE-1206 hosted carrier"]
fn quoted_ignored_note_is_read_by_opencode_after_enter() {
    println!("Through the real ADE core: OpenCode read of an ignored UTF-8 note");
    let mut draft = Draft::open(false);
    let quoted = format!("'{}'", draft.absolute(NOTE));
    draft.paste(&format!("{READ_NOTE} {quoted}"));
    draft.show("Folded note draft before Enter", &["[Pasted ~1 lines]"]);
    draft.still_a_draft();

    let (first, followup) = draft.submit(READ_NOTE, true);
    assert!(
        user_has(&first, &quoted),
        "user text retains the quoted worktree note path"
    );
    assert!(
        read_advertised(&first),
        "OpenCode must advertise read(path: string)"
    );
    let followup =
        followup.expect("OpenCode must return a tool result for the stand-in's read call");
    let results: Vec<_> = array(&followup["messages"])
        .filter(|message| message["role"] == "tool" && message["tool_call_id"] == CALL_ID)
        .collect();
    assert_eq!(
        results.len(),
        1,
        "one client-produced tool result for {CALL_ID}"
    );
    assert!(
        message_text(&results[0]["content"]).any(has_full_note),
        "read tool result must contain the complete UTF-8 fixture: {}",
        results[0]["content"]
    );
    println!(
        "OpenCode returned the complete {}-byte note in {CALL_ID}",
        NOTE_TEXT.len()
    );
}

#[test]
#[ignore = "needs the official OpenCode build and the ADE-1206 hosted carrier"]
fn missing_png_path_stays_text_after_enter() {
    println!("Through the real ADE core: OpenCode missing PNG path");
    let mut draft = Draft::open(false);
    let missing = draft.absolute(MISSING);
    draft.paste(&missing);
    draft.types(&format!(" {MISSING_AFTER}"));
    draft.show("Missing PNG draft before Enter", &[MISSING_AFTER]);
    draft.still_a_draft();

    let (request, _) = draft.submit(MISSING_AFTER, false);
    assert!(
        user_has(&request, &missing),
        "the complete missing PNG path arrives as user text"
    );
    assert_eq!(
        images(&request).count(),
        0,
        "a missing PNG supplies no image"
    );
}

#[test]
#[ignore = "needs the official OpenCode build and the ADE-1206 hosted carrier"]
fn file_completion_records_ignored_file_candidates_without_enter() {
    println!("Through the real ADE core: OpenCode @ completion of ignored paths");
    let mut draft = Draft::open(true);
    let visible = Command::new("git")
        .current_dir(&draft.checkout)
        .args(["check-ignore", "-q", "--", VISIBLE])
        .status()
        .unwrap();
    assert_eq!(
        visible.code(),
        Some(1),
        "the completion control is unignored"
    );
    for key in QUERY.chars() {
        draft.types(&key.to_string());
        thread::sleep(Duration::from_millis(100));
    }
    draft.show("Unignored completion control", &[QUERY, VISIBLE]);
    draft.still_a_draft();
    let screen = draft.core.screen(&draft.tab);
    println!("Completion after the search settled:\n{screen}");
    assert!(
        screen.contains(VISIBLE),
        "completion must still offer its visible control"
    );
    println!(
        "Ignored PNG offered: {}",
        screen.contains("ade1206 фото.png")
    );
    println!(
        "Ignored note offered: {}",
        screen.contains("ade1206 заметка.txt")
    );
    while draft.request(Instant::now()).is_some() {}
}
