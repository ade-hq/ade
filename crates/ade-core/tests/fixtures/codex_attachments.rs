//! ADE-1206: the real Codex TUI, through ADE's terminal IPC, against a Responses stand-in.

use std::{
    io::Read,
    path::Path,
    process::Command,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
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
const IMAGE_BEFORE: &str = "ADE1206_IMAGE_BEFORE";
const IMAGE_AFTER: &str = "ADE1206_IMAGE_AFTER";
const READ: &str = "ADE1206_READ_FILE";
const MISSING_AFTER: &str = "ADE1206_MISSING_AFTER";
const COMPLETION: &str = "@ade1206";
const COMPLETION_FILE: &str = "ade1206-visible.txt";
const CALL_ID: &str = "call_ade1206";
const REQUEST_WAIT: Duration = Duration::from_secs(30);
const OBSERVE: Duration = Duration::from_secs(1);
const DRAFT_MARKERS: &[(&str, &str)] = &[
    ("image_before", IMAGE_BEFORE),
    ("image_after", IMAGE_AFTER),
    ("read_file", READ),
    ("missing_after", MISSING_AFTER),
    ("completion_query", COMPLETION),
    ("completion_control_file", COMPLETION_FILE),
    ("photo_path", PHOTO),
    ("note_path", NOTE),
    ("missing_path", MISSING),
    ("note_payload", "ADE-1206 payload"),
    ("photo_base64", PNG),
];

fn quoted(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn paste(core: &mut Core, id: &Value, text: &str) {
    core.types(id, &format!("\x1b[200~{text}\x1b[201~"));
}

fn inputs(request: &Value) -> &[Value] {
    request["input"].as_array().expect("Responses input array")
}

fn contains_text(value: &Value, marker: &str) -> bool {
    match value {
        Value::String(text) => text.contains(marker),
        Value::Array(items) => items.iter().any(|item| contains_text(item, marker)),
        Value::Object(fields) => fields.values().any(|item| contains_text(item, marker)),
        _ => false,
    }
}

fn image_parts(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(image_parts).sum(),
        Value::Object(fields) => {
            usize::from(value["type"] == "input_image")
                + fields.values().map(image_parts).sum::<usize>()
        }
        _ => 0,
    }
}

fn draft_markers(value: &Value) -> Vec<&'static str> {
    DRAFT_MARKERS
        .iter()
        .filter_map(|&(label, marker)| contains_text(value, marker).then_some(label))
        .collect()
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

fn print_tool_schema(tools: &[Value], indent: usize) {
    for tool in tools {
        let name = tool["name"].as_str();
        let kind = tool["type"].as_str();
        let properties = &tool["parameters"]["properties"];
        let command_keys: Vec<_> = ["cmd", "command"]
            .into_iter()
            .filter(|key| properties.get(*key).is_some())
            .collect();
        println!(
            "{:indent$}tool name={name:?} type={kind:?} command_keys={command_keys:?}",
            ""
        );
        if let Some(nested) = tool["tools"].as_array() {
            print_tool_schema(nested, indent + 2);
        }
    }
}

fn read_note(request: &Value) -> Option<Value> {
    if user_parts(request, READ).is_none()
        || inputs(request)
            .iter()
            .any(|item| item["call_id"] == CALL_ID)
    {
        return None;
    }
    // Responses Lite advertises the entry point in a developer additional_tools item.
    inputs(request)
        .iter()
        .filter(|item| item["type"] == "additional_tools")
        .filter_map(|item| item["tools"].as_array())
        .flatten()
        .filter(|tool| tool["type"] == "namespace" && tool["name"] == "functions")
        .filter_map(|namespace| namespace["tools"].as_array())
        .flatten()
        .find(|tool| tool["type"] == "custom" && tool["name"] == "exec")?;

    // Encode the shell command as a JavaScript string. Codex runs it in its own sandbox.
    let cmd = json!(format!("cat -- {}", quoted(NOTE)));
    let source =
        format!("const result = await tools.exec_command({{ cmd: {cmd} }});\ntext(result.output);");
    Some(json!({
        "type": "custom_tool_call",
        "namespace": "functions",
        "name": "exec",
        "call_id": CALL_ID,
        "input": source
    }))
}

fn note_result(request: &Value) -> Option<&Value> {
    request["input"]
        .as_array()?
        .iter()
        .find(|item| item["type"] == "custom_tool_call_output" && item["call_id"] == CALL_ID)
}

type CapturedRequest = (Instant, Result<Value, serde_json::Error>);

struct Draft {
    bench: Bench,
    id: Value,
    requests: Receiver<CapturedRequest>,
    request_count: usize,
}

impl Draft {
    fn open() -> Self {
        let (send, requests) = mpsc::channel();
        let provider = model(move |line, body| {
            if line.split_whitespace().nth(1) != Some("/v1/responses") {
                return None;
            }
            let received_at = Instant::now();
            let request = serde_json::from_slice(body);
            let reply = request.as_ref().ok().and_then(read_note);
            let _ = send.send((received_at, request));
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
        fs::write(checkout.join(COMPLETION_FILE), "mention control\n").unwrap();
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
        let mut draft = Self {
            bench,
            id,
            requests,
            request_count: 0,
        };
        let (warmup, _) = draft
            .request(Instant::now() + REQUEST_WAIT, None)
            .expect("warmup Responses request");
        assert!(warmup["model"] == "gpt-6-sol", "warmup must use gpt-6-sol");
        assert!(user_parts(&warmup, WARMUP).is_some(), "warmup user turn");
        draft
    }

    fn request(&mut self, deadline: Instant, enter: Option<Instant>) -> Option<(Value, bool)> {
        let received = self
            .requests
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        let (received_at, request) = match received {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => panic!("Responses journal disconnected"),
        };
        self.request_count += 1;
        let number = self.request_count;
        let after_enter = enter.is_some_and(|enter| received_at >= enter);
        let phase = if after_enter {
            "after Enter"
        } else {
            "before Enter"
        };
        let request = request.unwrap_or_else(|error| {
            panic!(
                "Responses request #{number} {phase}: invalid JSON ({:?})",
                error.classify()
            )
        });
        let images = image_parts(&request);
        let markers = draft_markers(&request);
        let warmup = contains_text(&request, WARMUP);
        let note_result = note_result(&request).is_some();
        println!(
            "Responses request #{number} {phase}: images={images}, draft_markers={markers:?}, warmup={warmup}, note_result={note_result}"
        );
        if let Some(fields) = request.as_object() {
            let keys: Vec<_> = fields.keys().collect();
            println!("  request keys={keys:?}");
        }
        if let Some(tools) = request["tools"].as_array() {
            println!("  top-level tools");
            print_tool_schema(tools, 4);
        }
        if let Some(items) = request["input"].as_array() {
            for (index, item) in items.iter().enumerate() {
                let kind = item["type"].as_str();
                let images = image_parts(item);
                let markers = draft_markers(item);
                let warmup = contains_text(item, WARMUP);
                println!(
                    "  input[{index}]: type={kind:?}, images={images}, draft_markers={markers:?}, warmup={warmup}"
                );
                if let Some(tools) = item["tools"].as_array() {
                    print_tool_schema(tools, 4);
                }
            }
        }
        if !after_enter {
            assert!(
                images == 0 && markers.is_empty(),
                "Responses request #{number} carried draft data before Enter"
            );
        }
        Some((request, after_enter))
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

    fn still_a_draft(&mut self) {
        let deadline = Instant::now() + OBSERVE;
        while self.request(deadline, None).is_some() {}
        println!("no image or draft marker reached Responses before Enter");
    }

    fn submit(&mut self, marker: &str) -> (Value, Option<Value>) {
        // A request already captured at the stand-in stays pre-Enter even if dequeued later.
        let enter = Instant::now();
        self.bench.core.types(&self.id, "\r");
        let mut deadline = enter + REQUEST_WAIT;
        let mut submitted = None;
        let mut followup = None;
        while let Some((request, after_enter)) = self.request(deadline, Some(enter)) {
            if !after_enter {
                continue;
            }
            // A continuation may replay the user turn in its input history.
            if marker == READ && submitted.is_some() && note_result(&request).is_some() {
                assert!(
                    followup.is_none(),
                    "multiple Responses continuations carried the output for {CALL_ID}"
                );
                followup = Some(request);
                deadline = Instant::now() + OBSERVE;
            } else if contains_text(&request, marker) {
                assert!(
                    submitted.is_none(),
                    "multiple Responses requests carried the draft marker after Enter"
                );
                submitted = Some(request);
                deadline = Instant::now()
                    + if marker == READ {
                        REQUEST_WAIT
                    } else {
                        OBSERVE
                    };
            }
        }
        let submitted = submitted.expect("one Responses request with the draft marker after Enter");
        println!("exactly one Responses request carried the draft marker after Enter");
        (submitted, followup)
    }
}

/// Decode a one-row fixture even if Codex writes a fresh PNG. In the first row the PNG filters
/// use only the previous pixel (the row above is all zero).
fn assert_fixture_png(bytes: &[u8]) {
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG signature");
    let mut chunks = &bytes[8..];
    let mut compressed = Vec::new();
    let mut channels = None;
    while !chunks.is_empty() {
        let len = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        let data = &chunks[8..8 + len];
        match &chunks[4..8] {
            b"IHDR" => {
                assert!(data.starts_with(&[0, 0, 0, 3, 0, 0, 0, 1, 8]), "3x1, 8 bit");
                assert!(data[10..] == [0, 0, 0], "no interlace");
                channels = Some(match data[9] {
                    2 => 3,
                    6 => 4,
                    _ => panic!("unexpected fixture PNG color type"),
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
        assert!(pixel[..3] == expected, "fixture RGB pixel");
        if channels == 4 {
            assert!(pixel[3] == 255, "fixture alpha channel");
        }
    }
    println!("Responses received a 3x1 PNG with all three fixture pixels");
}

#[test]
#[ignore = "needs the official Codex build and the ADE-1206 hosted carrier"]
fn ignored_png_is_in_the_draft_and_on_the_wire_after_enter() {
    let mut draft = Draft::open();
    paste(
        &mut draft.bench.core,
        &draft.id,
        &format!("{IMAGE_BEFORE} "),
    );
    // Absolute host path, just as a file picked on a phone would be referenced.
    let cwd = draft.bench.core.tab(&draft.id)["cwd"]
        .as_str()
        .unwrap()
        .to_owned();
    draft.paste_path(Path::new(&cwd).join(PHOTO).to_str().unwrap());
    paste(&mut draft.bench.core, &draft.id, &format!(" {IMAGE_AFTER}"));
    draft.show("image draft", &[IMAGE_BEFORE, "[Image #1]", IMAGE_AFTER]);
    draft.still_a_draft();

    let (request, _) = draft.submit(IMAGE_AFTER);
    let parts = user_parts(&request, IMAGE_AFTER).expect("submitted image user turn");
    assert!(parts.iter().any(|part| {
        part["type"] == "input_text"
            && part["text"]
                .as_str()
                .is_some_and(|text| text.contains(IMAGE_BEFORE))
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
    let png = STANDARD
        .decode(png)
        .unwrap_or_else(|_| panic!("invalid fixture PNG Base64"));
    assert_fixture_png(&png);
}

#[test]
#[ignore = "needs the official Codex build and the ADE-1206 hosted carrier"]
fn quoted_ignored_note_is_read_by_codex_after_enter() {
    let mut draft = Draft::open();
    draft.paste_path(NOTE);
    paste(&mut draft.bench.core, &draft.id, &format!(" {READ}"));
    draft.show("ordinary file draft", &[NOTE, READ]);
    draft.still_a_draft();

    let (request, followup) = draft.submit(READ);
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
        "Codex must offer the custom functions.exec tool in additional_tools"
    );
    let followup = followup.expect("Codex's matching note read result");
    let result = note_result(&followup).expect("matching custom_tool_call_output");
    let has_full_note = match &result["output"] {
        Value::String(text) => text.contains(NOTE_TEXT),
        Value::Array(items) => items
            .iter()
            .filter(|item| item["type"] == "input_text")
            .filter_map(|item| item["text"].as_str())
            .collect::<String>()
            .contains(NOTE_TEXT),
        _ => false,
    };
    assert!(
        has_full_note,
        "custom_tool_call_output for {CALL_ID} must carry the entire UTF-8 fixture"
    );
    println!(
        "Responses received the full {}-byte UTF-8 fixture in custom_tool_call_output for {CALL_ID}",
        NOTE_TEXT.len()
    );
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

    let (request, _) = draft.submit(MISSING_AFTER);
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
    for key in COMPLETION.chars() {
        draft.bench.core.types(&draft.id, &key.to_string());
        std::thread::sleep(Duration::from_millis(100));
    }
    draft.show("visible file in @ completion", &[COMPLETION_FILE]);
    draft.still_a_draft();
    let screen = draft.bench.core.screen(&draft.id);
    println!("@ completion after the search settled:\n{screen}");
    assert!(screen.contains(COMPLETION_FILE), "{screen}");
    println!(
        "ignored note offered by @ completion: {}",
        screen.contains("ade1206 заметка.txt")
    );
    println!(
        "ignored photo offered by @ completion: {}",
        screen.contains("ade1206 фото.png")
    );
    while draft.request(Instant::now(), None).is_some() {}
}
