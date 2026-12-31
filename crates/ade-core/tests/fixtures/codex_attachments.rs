//! ADE-1206: the real Codex TUI, through ADE's terminal IPC, against a Responses stand-in.

use std::{
    io::Read,
    path::Path,
    process::Command,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::ZlibDecoder;

use super::{Bench, Core, Value, fs, json, model};

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAAEklEQVR4nGN4LuMvfzTCyPMqABMiA98JNQ7jAAAAAElFTkSuQmCC";
const PIXELS: [[u8; 3]; 3] = [[231, 28, 79], [31, 197, 88], [50, 73, 213]];
const PHOTO: &str = ".adehq/attachments/ade1206 фото.png";
const NOTE: &str = ".adehq/attachments/ade1206 заметка.txt";
const NOTE_TEXT: &str = "ADE-1206 payload\nСтрока с пробелами и Unicode.";
const MISSING: &str = ".adehq/attachments/ade1206 пропуск.png";
const WARMUP: &str = "ADE-1206 warmup";
const IMAGE_AFTER: &str = "ADE1206_IMAGE_AFTER";
const READ: &str = "ADE1206_READ_FILE";
const MISSING_AFTER: &str = "ADE1206_MISSING_AFTER";
const CALL_ID: &str = "call_ade1206";

fn quoted(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn paste(core: &mut Core, id: &Value, text: &str) {
    core.types(id, &format!("\x1b[200~{text}\x1b[201~"));
}

fn inputs(request: &Value) -> &[Value] {
    request["input"].as_array().expect("Responses input array")
}

fn marker_labels(value: &Value) -> Vec<&'static str> {
    fn contains(value: &Value, marker: &str) -> bool {
        match value {
            Value::String(text) => text.contains(marker),
            Value::Array(items) => items.iter().any(|item| contains(item, marker)),
            Value::Object(fields) => fields.values().any(|item| contains(item, marker)),
            _ => false,
        }
    }

    let note_base64 = STANDARD.encode(NOTE_TEXT);
    [
        ("warmup", WARMUP),
        ("photo_path", PHOTO),
        ("note_path", NOTE),
        ("missing_path", MISSING),
        ("note_payload", NOTE_TEXT),
        ("note_payload_marker", "ADE-1206 payload"),
        ("exact_note_base64", note_base64.as_str()),
        ("exact_photo_base64", PNG),
        ("image_before", "ADE1206_IMAGE_BEFORE"),
        ("image_after", IMAGE_AFTER),
        ("read_file", READ),
        ("missing_after", MISSING_AFTER),
        ("completion_query", "@ade1206"),
        ("completion_control_file", "ade1206-visible.txt"),
        ("read_call_id", CALL_ID),
    ]
    .into_iter()
    .filter_map(|(label, marker)| contains(value, marker).then_some(label))
    .collect()
}

fn log_request_shape(label: &str, request: &Value) {
    fn image_parts(item: &Value) -> usize {
        item["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "input_image")
            .count()
    }

    let input = request.get("input");
    let input_kind = match input {
        Some(Value::Array(_)) => "array",
        Some(Value::String(_)) => "string",
        None => "missing",
        _ => "other",
    };
    let items = input
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let item_kinds: Vec<_> = items
        .iter()
        .map(
            |item| match (item["role"].as_str(), item["type"].as_str()) {
                (Some("user"), _) => "user",
                (Some("developer"), _) => "developer",
                (Some("system"), _) => "system",
                (Some("assistant"), _) => "assistant",
                (_, Some("function_call")) => "function_call",
                (_, Some("function_call_output")) => "function_call_output",
                (_, Some("reasoning")) => "reasoning",
                _ => "other",
            },
        )
        .collect();
    let mut user_turns: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item["role"] == "user")
        .map(|(index, item)| {
            json!({"index": index, "markers": marker_labels(item), "image_parts": image_parts(item)})
        })
        .collect();
    if let Some(input @ Value::String(_)) = input {
        user_turns.push(json!({"index": 0, "markers": marker_labels(input), "image_parts": 0}));
    }
    let summary = json!({
        "input_kind": input_kind,
        "item_kinds": item_kinds,
        "has_previous_response_id": request["previous_response_id"].is_string(),
        "user_turn_count": user_turns.len(),
        "user_turns": user_turns,
        "markers": marker_labels(request),
        "image_parts": items.iter().map(image_parts).sum::<usize>(),
    });
    println!("Codex Responses {label}: {summary}");
}

fn user_parts<'a>(request: &'a Value, marker: &str) -> Option<&'a [Value]> {
    request["input"].as_array()?.iter().rev().find_map(|item| {
        let parts = item["content"].as_array()?;
        (item["role"] == "user"
            && parts.iter().any(|part| {
                part["type"] == "input_text"
                    && part["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(marker))
            }))
        .then_some(parts.as_slice())
    })
}

fn read_note(request: &Value) -> Option<Value> {
    if user_parts(request, READ).is_none()
        || inputs(request)
            .iter()
            .any(|item| item["call_id"] == CALL_ID)
    {
        return None;
    }
    // Use the tool this release actually advertises. Its command runs inside Codex's sandbox.
    let tools = request["tools"].as_array()?;
    let name = ["shell_command", "exec_command"]
        .into_iter()
        .find(|name| tools.iter().any(|tool| tool["name"] == *name))?;
    let args = json!({"command": format!("cat -- {}", quoted(NOTE))});
    Some(json!({
        "type": "function_call", "id": "fc_ade1206", "call_id": CALL_ID,
        "name": name, "arguments": args.to_string()
    }))
}

struct Draft {
    bench: Bench,
    id: Value,
    requests: Receiver<Result<Value, serde_json::Error>>,
}

impl Draft {
    fn open() -> Self {
        let (send, requests) = mpsc::channel();
        let provider = model(move |line, body| {
            if line.split_whitespace().nth(1) != Some("/v1/responses") {
                return None;
            }
            let request = serde_json::from_slice(body);
            let reply = request.as_ref().ok().and_then(read_note);
            let _ = send.send(request);
            reply
        });
        let mut bench = Bench::with_provider(provider);
        bench.own_settings("approval_policy = 'never'\nsandbox_mode = 'read-only'\n");
        let project = bench.core.project("attachment-proof");
        let worktree = bench.core.write(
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
        fs::write(checkout.join("ade1206-visible.txt"), "mention control\n").unwrap();
        for path in [PHOTO, NOTE] {
            let ignored = Command::new("git")
                .current_dir(checkout)
                .args(["check-ignore", "-v", "--", path])
                .output()
                .unwrap();
            let rule = String::from_utf8_lossy(&ignored.stdout);
            assert!(
                ignored.status.success() && rule.starts_with(".adehq/.gitignore:1:*"),
                "{path} must be untracked and ignored by .adehq/.gitignore: {ignored:?}"
            );
            println!("git ignores {path} via .adehq/.gitignore");
        }
        assert!(!checkout.join(MISSING).exists());

        let started = bench.core.write(
            "agent.start",
            json!({
                "project_id": project, "role": {"key": "agent", "title": "Agent"},
                "client": "codex", "account_id": bench.account, "prompt": WARMUP,
                "cwd": {"kind": "worktree", "worktree_id": worktree["id"]},
                "profile": {"permission": "default"}, "size": {"cols": 180, "rows": 42}
            }),
        );
        let id = started["terminal"]["id"].clone();
        assert_eq!(bench.core.tab(&id)["cwd"], worktree["path"]);
        bench.turn(started, 1);
        let draft = Self {
            bench,
            id,
            requests,
        };
        let warmup = draft.request("warmup");
        assert!(warmup["model"] == "gpt-6-sol", "warmup must use gpt-6-sol");
        assert!(user_parts(&warmup, WARMUP).is_some(), "warmup user turn");
        draft
    }

    fn request(&self, label: &str) -> Value {
        let request = self
            .requests
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|error| panic!("{label}: no Responses request: {error}"))
            .unwrap_or_else(|error| {
                panic!("{label}: invalid Responses JSON ({:?})", error.classify())
            });
        log_request_shape(label, &request);
        request
    }

    fn paste_path(&mut self, path: &str) {
        paste(&mut self.bench.core, &self.id, &quoted(path));
    }

    fn show(&mut self, label: &str, words: &[&str]) -> String {
        let screen = self.bench.core.until(label, |core| {
            let screen = core.screen(&self.id);
            words
                .iter()
                .all(|word| screen.contains(word))
                .then_some(screen)
        });
        println!("{label}:\n{screen}");
        screen
    }

    fn still_a_draft(&self) {
        let received = self.requests.recv_timeout(Duration::from_secs(1));
        match &received {
            Ok(Ok(request)) => log_request_shape("extra request before Enter", request),
            Ok(Err(error)) => println!(
                "Codex Responses extra request before Enter: invalid JSON ({:?})",
                error.classify()
            ),
            Err(_) => {}
        }
        assert!(
            matches!(received, Err(RecvTimeoutError::Timeout)),
            "the provider received a request before the person's Enter"
        );
        println!("no Responses request while the draft was visible");
    }

    fn enter(&mut self) {
        self.bench.core.types(&self.id, "\r");
    }
}

/// Decode a one-row fixture even if Codex writes a fresh PNG. In the first row the PNG filters
/// use only the previous pixel (the row above is all zero).
fn assert_fixture_png(bytes: &[u8]) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let mut chunks = &bytes[8..];
    let mut compressed = Vec::new();
    let mut channels = None;
    while !chunks.is_empty() {
        let len = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        let data = &chunks[8..8 + len];
        match &chunks[4..8] {
            b"IHDR" => {
                assert_eq!(&data[..9], &[0, 0, 0, 3, 0, 0, 0, 1, 8], "3x1, 8 bit");
                assert_eq!(&data[10..], &[0, 0, 0], "no interlace");
                channels = Some(match data[9] {
                    2 => 3,
                    6 => 4,
                    other => panic!("unexpected fixture PNG color type {other}"),
                });
            }
            b"IDAT" => compressed.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        chunks = &chunks[12 + len..];
    }
    let channels = channels.expect("PNG IHDR");
    let mut row = Vec::new();
    ZlibDecoder::new(compressed.as_slice())
        .take(1 + 3 * 4 + 1)
        .read_to_end(&mut row)
        .unwrap();
    assert_eq!(row.len(), 1 + 3 * channels);
    let filter = row.remove(0);
    assert!(filter <= 4, "PNG filter {filter}");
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
        assert_eq!(&pixel[..3], expected);
        if channels == 4 {
            assert_eq!(pixel[3], 255);
        }
    }
    println!("Responses received a 3x1 PNG with all three fixture pixels");
}

#[test]
#[ignore = "needs the official Codex build and the ADE-1206 hosted carrier"]
fn ignored_png_is_in_the_draft_and_on_the_wire_after_enter() {
    let mut draft = Draft::open();
    paste(&mut draft.bench.core, &draft.id, "ADE1206_IMAGE_BEFORE ");
    // Absolute host path, just as a file picked on a phone would be referenced.
    let cwd = draft.bench.core.tab(&draft.id)["cwd"]
        .as_str()
        .unwrap()
        .to_owned();
    draft.paste_path(Path::new(&cwd).join(PHOTO).to_str().unwrap());
    paste(&mut draft.bench.core, &draft.id, &format!(" {IMAGE_AFTER}"));
    draft.show(
        "image draft",
        &["ADE1206_IMAGE_BEFORE", "[Image #1]", IMAGE_AFTER],
    );
    draft.still_a_draft();

    draft.enter();
    let request = draft.request("submitted image");
    let parts = user_parts(&request, IMAGE_AFTER).expect("submitted image user turn");
    assert!(parts.iter().any(|part| {
        part["type"] == "input_text"
            && part["text"]
                .as_str()
                .is_some_and(|text| text.contains("ADE1206_IMAGE_BEFORE"))
    }));
    let images: Vec<_> = parts
        .iter()
        .filter(|part| part["type"] == "input_image")
        .collect();
    assert_eq!(images.len(), 1, "one image in the submitted user turn");
    let png = images[0]["image_url"]
        .as_str()
        .and_then(|url| url.strip_prefix("data:image/png;base64,"))
        .expect("inline PNG data URL in input_image");
    assert_fixture_png(&STANDARD.decode(png).unwrap());
}

#[test]
#[ignore = "needs the official Codex build and the ADE-1206 hosted carrier"]
fn quoted_ignored_note_is_read_by_codex_after_enter() {
    let mut draft = Draft::open();
    draft.paste_path(NOTE);
    paste(&mut draft.bench.core, &draft.id, &format!(" {READ}"));
    draft.show("ordinary file draft", &[NOTE, READ]);
    draft.still_a_draft();

    draft.enter();
    let request = draft.request("submitted file reference");
    let parts = user_parts(&request, READ).expect("submitted file user turn");
    assert!(parts.iter().any(|part| {
        part["type"] == "input_text"
            && part["text"]
                .as_str()
                .is_some_and(|text| text.contains(&quoted(NOTE)))
    }));
    assert!(parts.iter().all(|part| part["type"] != "input_image"));
    assert!(
        read_note(&request).is_some(),
        "Codex must offer a shell tool"
    );
    let followup = draft.request("Codex's note read result");
    assert!(
        inputs(&followup).iter().any(|item| {
            item["type"] == "function_call_output"
                && item["call_id"] == CALL_ID
                && item["output"]
                    .as_str()
                    .is_some_and(|text| text.contains(NOTE_TEXT))
        }),
        "the matching Codex tool output must carry the UTF-8 fixture"
    );
    println!("Responses received the UTF-8 fixture through {CALL_ID}");
}

#[test]
#[ignore = "needs the official Codex build and the ADE-1206 hosted carrier"]
fn missing_png_path_stays_text_after_enter() {
    let mut draft = Draft::open();
    draft.paste_path(MISSING);
    paste(
        &mut draft.bench.core,
        &draft.id,
        &format!(" {MISSING_AFTER}"),
    );
    let screen = draft.show("missing image path draft", &[MISSING, MISSING_AFTER]);
    assert!(!screen.contains("[Image #1]"), "{screen}");
    draft.still_a_draft();

    draft.enter();
    let request = draft.request("submitted missing image reference");
    let parts = user_parts(&request, MISSING_AFTER).expect("missing image user turn");
    assert!(parts.iter().all(|part| part["type"] != "input_image"));
    assert!(parts.iter().any(|part| {
        part["type"] == "input_text"
            && part["text"]
                .as_str()
                .is_some_and(|text| text.contains(&quoted(MISSING)))
    }));
    println!("Responses received only a quoted path for the missing PNG");
}

#[test]
#[ignore = "needs the official Codex build and the ADE-1206 hosted carrier"]
fn file_completion_reports_whether_the_ignored_note_is_offered() {
    let mut draft = Draft::open();
    // Space the keys like normal typing so they do not land in Codex's paste burst.
    for key in "@ade1206".chars() {
        draft.bench.core.types(&draft.id, &key.to_string());
        std::thread::sleep(Duration::from_millis(100));
    }
    draft.show("visible file in @ completion", &["ade1206-visible.txt"]);
    draft.still_a_draft();
    let screen = draft.bench.core.screen(&draft.id);
    println!("@ completion after the search settled:\n{screen}");
    assert!(screen.contains("ade1206-visible.txt"), "{screen}");
    println!(
        "ignored note offered by @ completion: {}",
        screen.contains("ade1206 заметка.txt")
    );
    println!(
        "ignored photo offered by @ completion: {}",
        screen.contains("ade1206 фото.png")
    );
}
