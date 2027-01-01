//! ADE-1206: the official Claude Code TUI, started by the real core, against the Messages stand-in.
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

#[allow(dead_code)] // Other real-client harnesses use the remaining helpers.
#[path = "fixtures/real_client.rs"]
mod real_client;
#[path = "fixtures/claude_attachments_stand_in.rs"]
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
const WARMUP: &str = "ADE-1206 Claude warm-up";
const IMAGE_BEFORE: &str = "ADE1206_CLAUDE_IMAGE_BEFORE";
const IMAGE_AFTER: &str = "ADE1206_CLAUDE_IMAGE_AFTER";
const READ_NOTE: &str = "ADE1206_CLAUDE_READ_NOTE";
const MISSING_AFTER: &str = "ADE1206_CLAUDE_MISSING_AFTER";
const CALL_ID: &str = "toolu_ade1206_claude_read";
const MESSAGES: &str = "/v1/messages";
const WAIT: Duration = Duration::from_secs(30);
const OBSERVE: Duration = Duration::from_secs(1);
const DRAFT_MARKERS: &[(&str, &str)] = &[
    ("image_before", IMAGE_BEFORE),
    ("image_after", IMAGE_AFTER),
    ("read_note", READ_NOTE),
    ("missing_after", MISSING_AFTER),
    ("completion_query", QUERY),
    ("completion_control", VISIBLE),
    ("photo_path", "ade1206 фото.png"),
    ("note_path", "ade1206 заметка.txt"),
    ("missing_path", "ade1206 пропуск.png"),
    ("note_payload", "ADE-1206 payload"),
    ("photo_data", PNG),
];

fn contains_text(value: &Value, marker: &str) -> bool {
    match value {
        Value::String(text) => text.contains(marker),
        Value::Array(items) => items.iter().any(|item| contains_text(item, marker)),
        Value::Object(fields) => fields.values().any(|item| contains_text(item, marker)),
        _ => false,
    }
}

fn image_count(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(image_count).sum(),
        Value::Object(fields) => {
            usize::from(value["type"] == "image") + fields.values().map(image_count).sum::<usize>()
        }
        _ => 0,
    }
}

/// Anthropic allows both a string and a list of content blocks in a user message.
fn current_user_content(body: &Value) -> impl Iterator<Item = &Value> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .take_while(|message| message["role"] != "assistant")
        .filter(|message| message["role"] == "user")
        .map(|message| &message["content"])
}

fn user_text_contains(body: &Value, marker: &str) -> bool {
    current_user_content(body).any(|content| {
        content.as_str().is_some_and(|text| text.contains(marker))
            || content.as_array().into_iter().flatten().any(|part| {
                part["type"] == "text"
                    && part["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(marker))
            })
    })
}

fn user_blocks(body: &Value) -> impl Iterator<Item = &Value> {
    current_user_content(body)
        .filter_map(Value::as_array)
        .flatten()
}

fn read_result(body: &Value) -> Option<&Value> {
    user_blocks(body).find(|part| part["type"] == "tool_result" && part["tool_use_id"] == CALL_ID)
}

fn read_tool_advertised(body: &Value) -> bool {
    body["tools"].as_array().into_iter().flatten().any(|tool| {
        tool["name"] == "Read"
            && tool["input_schema"]["properties"]["file_path"]["type"] == "string"
    })
}

struct Captured {
    at: Instant,
    path: String,
    body: Value,
}

struct Draft {
    core: Core,
    tab: Value,
    requests: Receiver<Captured>,
    warmup_seen: bool,
    checkout: PathBuf,
    photo: String,
    note: String,
    missing: String,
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
    fn open(can_read_note: bool, completion: bool) -> Self {
        let vendor = std::env::var_os("ADE_CLAUDE").expect("the isolated carrier sets ADE_CLAUDE");
        let mut core = Core::start("claude", Path::new(&vendor));
        let project = core.project("claude-attachment-proof");
        let worktree = core.write(
            "worktree.create",
            json!({
                "project_id": project, "task": "attachments",
                "branch": {"name": "attachments", "mode": "new"}, "base": {"ref": "main"}
            }),
        )["worktree"]
            .clone();
        let checkout = Path::new(worktree["path"].as_str().unwrap());
        fs::create_dir_all(checkout.join(".adehq/attachments")).unwrap();
        fs::write(checkout.join(".adehq/.gitignore"), "*\n").unwrap();
        fs::write(checkout.join(PHOTO), STANDARD.decode(PNG).unwrap()).unwrap();
        fs::write(checkout.join(NOTE), NOTE_TEXT).unwrap();
        if completion {
            commit_completion_control(checkout, &core.root.join("home"));
        }
        for relative in [PHOTO, NOTE] {
            let ignored = Command::new("git")
                .current_dir(checkout)
                .args(["check-ignore", "-v", "--", relative])
                .output()
                .unwrap();
            assert!(
                ignored.status.success() && ignored.stdout.starts_with(b".adehq/.gitignore:1:*\t"),
                "{relative} must be ignored by the worktree's .adehq/.gitignore"
            );
        }
        assert!(!checkout.join(MISSING).exists());

        let photo = checkout.join(PHOTO).into_os_string().into_string().unwrap();
        let note = checkout.join(NOTE).into_os_string().into_string().unwrap();
        let missing = checkout
            .join(MISSING)
            .into_os_string()
            .into_string()
            .unwrap();
        let quoted_note = format!("'{note}'");
        let note_for_tool = note.clone();
        let (send, requests) = mpsc::channel();
        stand_in::start(move |at, path, body| {
            let _ = send.send(Captured {
                at,
                path: path.to_owned(),
                body: body.clone(),
            });
            (can_read_note
                && path == MESSAGES
                && read_result(body).is_none()
                && user_text_contains(body, READ_NOTE)
                && user_text_contains(body, &quoted_note)
                && read_tool_advertised(body))
            .then(|| {
                json!({"type": "tool_use", "id": CALL_ID, "name": "Read",
                    "input": {"file_path": note_for_tool}})
            })
        });

        let account = stand_in::account(&mut core);
        let started = core.write(
            "agent.start",
            json!({
                "project_id": project, "role": {"key": "agent", "title": "Agent"},
                "client": "claude_code", "account_id": account, "prompt": WARMUP,
                "cwd": {"kind": "worktree", "worktree_id": worktree["id"]},
                "profile": {"permission": "default"}, "size": {"cols": 180, "rows": 42}
            }),
        );
        let tab = started["terminal"]["id"].clone();
        assert_eq!(core.tab(&tab)["cwd"], worktree["path"]);
        core.until("the real Claude Code warm-up turn ends", |core| {
            let terminal = core.tab(&tab);
            (terminal["generation"] == 1
                && terminal["agent"]["session"]["verification"] == "verified"
                && terminal["agent"]["state"] == "waiting_input")
                .then_some(())
        });
        let mut draft = Self {
            core,
            tab,
            requests,
            warmup_seen: false,
            checkout: checkout.to_owned(),
            photo,
            note,
            missing,
        };
        while draft.request(Instant::now(), None).is_some() {}
        assert!(draft.warmup_seen, "warm-up user text must reach Messages");
        draft
    }

    fn paste(&mut self, text: &str) {
        self.core
            .types(&self.tab, &format!("\x1b[200~{text}\x1b[201~"));
    }

    fn show(&mut self, label: &str, words: &[&str]) {
        let screen = self.core.until(label, |core| {
            let screen = core.screen(&self.tab);
            words
                .iter()
                .all(|word| screen.contains(word))
                .then_some(screen)
        });
        println!("{label}:\n{screen}");
    }

    fn request(&mut self, deadline: Instant, enter: Option<Instant>) -> Option<(Captured, bool)> {
        let request = match self
            .requests
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => {
                panic!("Claude Code request journal disconnected")
            }
        };
        let after_enter = enter.is_some_and(|enter| request.at >= enter);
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
        let read_offered = read_tool_advertised(&request.body);
        let result = read_result(&request.body).is_some();
        println!(
            "Claude Code {} {phase}: images={images}, draft_markers={markers:?}, Read={read_offered}, matching_result={result}",
            request.path
        );
        if request.path == MESSAGES {
            assert!(
                request.body["messages"].is_array(),
                "Messages request must be decoded"
            );
            self.warmup_seen |= user_text_contains(&request.body, WARMUP);
        }
        if !after_enter {
            assert_eq!(images, 0, "Claude Code sent an image before Enter");
            assert!(
                markers.is_empty(),
                "Claude Code sent draft data before Enter: {markers:?}"
            );
        }
        Some((request, after_enter))
    }

    fn still_a_draft(&mut self) {
        let deadline = Instant::now() + OBSERVE;
        while self.request(deadline, None).is_some() {}
        println!("No image or draft marker reached the stand-in before Enter");
    }

    fn submit(&mut self, marker: &str) -> (Value, Option<Value>) {
        let enter = Instant::now();
        self.core.types(&self.tab, "\r");
        let mut deadline = enter + WAIT;
        let mut first = None;
        let mut continuation = None;
        while let Some((request, after_enter)) = self.request(deadline, Some(enter)) {
            if !after_enter || request.path != MESSAGES {
                continue;
            }
            if marker == READ_NOTE && read_result(&request.body).is_some() {
                assert!(
                    first.is_some(),
                    "matching tool result preceded the first request"
                );
                assert!(
                    continuation.is_none(),
                    "multiple tool results for {CALL_ID}"
                );
                continuation = Some(request.body);
                deadline = Instant::now() + OBSERVE;
            } else if user_text_contains(&request.body, marker) {
                assert!(
                    first.is_none(),
                    "multiple Messages requests carried the submitted draft"
                );
                let expects_read = marker == READ_NOTE && read_tool_advertised(&request.body);
                first = Some(request.body);
                if !expects_read {
                    deadline = Instant::now() + OBSERVE;
                }
            }
        }
        let first = first.expect("one Messages request with the draft marker after Enter");
        println!("Exactly one first Messages request carried the draft after Enter");
        (first, continuation)
    }
}

/// Compare the lossless fixture even if Claude Code rewrites it as another RGB or RGBA PNG.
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
                assert!(data.starts_with(&[0, 0, 0, 3, 0, 0, 0, 1, 8]), "3x1, 8 bit");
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

fn has_full_note(text: &str) -> bool {
    if text.contains(NOTE_TEXT) {
        return true;
    }
    // Read can prefix each file line with its number, as cat -n does.
    let expected: Vec<_> = NOTE_TEXT.lines().collect();
    let lines: Vec<_> = text.lines().collect();
    lines.windows(expected.len()).any(|window| {
        window
            .iter()
            .zip(&expected)
            .enumerate()
            .all(|(index, (line, expected))| {
                line.split_once('\t').is_some_and(|(number, contents)| {
                    number.trim().parse::<usize>() == Ok(index + 1) && contents == *expected
                })
            })
    })
}

#[test]
#[ignore = "needs the two official Claude Code builds and the ADE-1206 hosted carrier"]
fn ignored_png_is_in_messages_after_enter() {
    println!("Through the real ADE core: Claude Code ignored PNG paste");
    let mut draft = Draft::open(false, false);
    draft.paste(&format!("{IMAGE_BEFORE} "));
    draft.show("image draft before the path paste", &[IMAGE_BEFORE]);
    let photo = draft.photo.clone();
    draft.paste(&photo);
    draft.paste(&format!(" {IMAGE_AFTER}"));
    draft.show("image draft", &[IMAGE_BEFORE, IMAGE_AFTER]);
    draft.still_a_draft();

    let (first, _) = draft.submit(IMAGE_AFTER);
    assert!(user_text_contains(&first, IMAGE_BEFORE));
    let images: Vec<_> = user_blocks(&first)
        .filter(|part| part["type"] == "image")
        .collect();
    assert_eq!(
        images.len(),
        1,
        "one inline image in the submitted user turn"
    );
    let source = &images[0]["source"];
    assert_eq!(source["type"], "base64");
    assert_eq!(source["media_type"], "image/png");
    let encoded = source["data"].as_str().expect("inline base64 PNG data");
    let png = STANDARD.decode(encoded).expect("valid image base64");
    check_png_pixels(&png);
    println!("Messages received a 3x1 PNG with all three fixture pixels");
}

#[test]
#[ignore = "needs the official Claude Code builds and the ADE-1206 hosted carrier"]
fn product_png_paste_with_trailing_space_reaches_messages_after_enter() {
    println!("Through the real ADE core: Claude Code product PNG paste bytes");
    let mut draft = Draft::open(false, false);
    assert!(draft.photo.contains("ade1206 фото.png"));
    draft.paste(&format!("{IMAGE_BEFORE} "));
    draft.show("image draft before the product paste", &[IMAGE_BEFORE]);
    draft
        .core
        .types(&draft.tab, &format!("\x1b[200~{}\x1b[201~ ", draft.photo));
    draft.paste(IMAGE_AFTER);
    draft.show("product image draft", &[IMAGE_BEFORE, IMAGE_AFTER]);
    draft.still_a_draft();

    let (first, _) = draft.submit(IMAGE_AFTER);
    assert!(user_text_contains(&first, IMAGE_BEFORE));
    let images: Vec<_> = user_blocks(&first)
        .filter(|part| part["type"] == "image")
        .collect();
    assert_eq!(images.len(), 1, "one inline image in the first user turn");
    let source = &images[0]["source"];
    assert_eq!(source["type"], "base64");
    assert_eq!(source["media_type"], "image/png");
    let encoded = source["data"].as_str().expect("inline base64 PNG data");
    let png = STANDARD.decode(encoded).expect("valid image base64");
    check_png_pixels(&png);
    println!("Messages received all three PNG pixels from the product paste bytes");
}

#[test]
#[ignore = "needs the two official Claude Code builds and the ADE-1206 hosted carrier"]
fn quoted_ignored_note_is_read_by_claude_after_enter() {
    println!("Through the real ADE core: Claude Code Read of an ignored UTF-8 note");
    let mut draft = Draft::open(true, false);
    let note = draft.note.clone();
    let quoted = format!("'{note}'");
    draft.paste(&quoted);
    draft.paste(&format!(" {READ_NOTE}"));
    draft.show("UTF-8 file draft", &[&note, READ_NOTE]);
    draft.still_a_draft();

    let (first, continuation) = draft.submit(READ_NOTE);
    assert!(
        user_text_contains(&first, &quoted),
        "submitted user text includes the quoted host path"
    );
    assert_eq!(image_count(&first), 0);
    assert!(
        read_tool_advertised(&first),
        "Claude Code must advertise Read(file_path)"
    );
    let continuation = continuation.expect("Claude Code's Read continuation");
    let result = read_result(&continuation).expect("tool_result for the matching Read id");
    assert_ne!(
        result["is_error"], true,
        "Claude Code's Read returned an error"
    );
    let content = &result["content"];
    let has_note =
        content.as_str().is_some_and(has_full_note)
            || content.as_array().into_iter().flatten().any(|part| {
                part["type"] == "text" && part["text"].as_str().is_some_and(has_full_note)
            });
    assert!(
        has_note,
        "Read tool_result must include the complete UTF-8 fixture"
    );
    println!(
        "Messages received all {} UTF-8 bytes in tool_result for {CALL_ID}",
        NOTE_TEXT.len()
    );
}

#[test]
#[ignore = "needs the two official Claude Code builds and the ADE-1206 hosted carrier"]
fn missing_png_path_stays_text_after_enter() {
    println!("Through the real ADE core: Claude Code missing PNG path");
    let mut draft = Draft::open(false, false);
    let missing = draft.missing.clone();
    draft.paste(&missing);
    draft.paste(&format!(" {MISSING_AFTER}"));
    draft.show("missing PNG draft", &[&missing, MISSING_AFTER]);
    draft.still_a_draft();

    let (first, _) = draft.submit(MISSING_AFTER);
    assert!(
        user_text_contains(&first, &missing),
        "unresolved path arrives as user text"
    );
    assert_eq!(image_count(&first), 0, "an absent PNG supplies no image");
    println!("Messages received the missing PNG path as text");
}

#[test]
#[ignore = "needs the two official Claude Code builds and the ADE-1206 hosted carrier"]
fn file_completion_reports_whether_ignored_files_are_offered() {
    println!("Through the real ADE core: Claude Code @ completion of ignored paths");
    let mut draft = Draft::open(false, true);
    let visible = Command::new("git")
        .current_dir(&draft.checkout)
        .args(["check-ignore", "-q", "--", VISIBLE])
        .status()
        .unwrap();
    assert_eq!(
        visible.code(),
        Some(1),
        "the completion control must be unignored"
    );
    for key in QUERY.chars() {
        draft.core.types(&draft.tab, &key.to_string());
        thread::sleep(Duration::from_millis(100));
    }
    draft.show("visible file in @ completion", &[VISIBLE]);
    draft.still_a_draft();
    let screen = draft.core.screen(&draft.tab);
    assert!(
        screen.contains(VISIBLE),
        "the unignored control must still be offered"
    );
    println!("Completion after the search settled:\n{screen}");
    println!(
        "Ignored note offered: {}",
        screen.contains("ade1206 заметка.txt")
    );
    println!(
        "Ignored PNG offered: {}",
        screen.contains("ade1206 фото.png")
    );
    while draft.request(Instant::now(), None).is_some() {}
}
