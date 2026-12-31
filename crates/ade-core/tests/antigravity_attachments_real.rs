//! ADE-1206: the two pinned Antigravity TUIs through the real core and a loopback Gemini stand-in.

#![cfg(feature = "test-loopback")]

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::ZlibDecoder;
use serde_json::{Value, json};

#[allow(dead_code)] // The other real-client targets also use stop-pause and control helpers.
#[path = "fixtures/real_client.rs"]
mod real_client;
#[path = "fixtures/antigravity_attachments_stand_in.rs"]
mod stand_in;

use real_client::Core;
use stand_in::Request;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAAEklEQVR4nGN4LuMvfzTCyPMqABMiA98JNQ7jAAAAAElFTkSuQmCC";
const PIXELS: [[u8; 3]; 3] = [[231, 28, 79], [31, 197, 88], [50, 73, 213]];
const PHOTO: &str = ".adehq/attachments/ade1206 фото.png";
const NOTE: &str = ".adehq/attachments/ade1206 заметка.txt";
const NOTE_TEXT: &str = "ADE-1206 payload\nСтрока с пробелами и Unicode.";
const MISSING: &str = ".adehq/attachments/ade1206 пропуск.png";
const VISIBLE: &str = "ade1206-visible.txt";
const QUERY: &str = "@ade1206";
const WARMUP: &str = "ADE-1206 Antigravity warm-up";
const IMAGE_BEFORE: &str = "ADE1206_AGY_IMAGE_BEFORE";
const IMAGE_AFTER: &str = "ADE1206_AGY_IMAGE_AFTER";
const READ_NOTE: &str = "ADE1206_AGY_READ_NOTE";
const MISSING_AFTER: &str = "ADE1206_AGY_MISSING_AFTER";
const READ_TOOL: &str = "read_file";
const WAIT: Duration = Duration::from_secs(30);
const OBSERVE: Duration = Duration::from_secs(1);
const DRAFT_MARKERS: &[&str] = &[
    IMAGE_BEFORE,
    IMAGE_AFTER,
    READ_NOTE,
    MISSING_AFTER,
    QUERY,
    VISIBLE,
    "ade1206 фото.png",
    "ade1206 заметка.txt",
    "ade1206 пропуск.png",
    "ADE-1206 payload",
    PNG,
];

fn contains_text(value: &Value, marker: &str) -> bool {
    match value {
        Value::String(text) => text.contains(marker),
        Value::Array(items) => items.iter().any(|item| contains_text(item, marker)),
        Value::Object(fields) => fields.values().any(|item| contains_text(item, marker)),
        _ => false,
    }
}

fn wire_field<'a>(value: &'a Value, camel: &str, snake: &str) -> &'a Value {
    value.get(camel).unwrap_or(&value[snake])
}

fn inline_data(part: &Value) -> &Value {
    wire_field(part, "inlineData", "inline_data")
}

fn file_data(part: &Value) -> &Value {
    wire_field(part, "fileData", "file_data")
}

fn is_media_part(part: &Value) -> bool {
    !inline_data(part).is_null() || !file_data(part).is_null()
}

fn media_count(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(media_count).sum(),
        Value::Object(fields) => {
            usize::from(is_media_part(value)) + fields.values().map(media_count).sum::<usize>()
        }
        _ => 0,
    }
}

fn items(value: &Value) -> impl DoubleEndedIterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn user_parts(body: &Value) -> impl Iterator<Item = &Value> {
    items(&body["contents"])
        .rev()
        .take_while(|content| content["role"] != "model")
        .filter(|content| content["role"] == "user")
        .flat_map(|content| items(&content["parts"]))
}

fn user_text_contains(body: &Value, marker: &str) -> bool {
    user_parts(body).any(|part| contains_text(&part["text"], marker))
}

fn generate(request: &Request) -> bool {
    request.path.ends_with(":streamGenerateContent") || request.path.ends_with(":generateContent")
}

fn tools(body: &Value) -> impl Iterator<Item = &Value> {
    items(&body["tools"]).flat_map(|tool| {
        items(wire_field(
            tool,
            "functionDeclarations",
            "function_declarations",
        ))
    })
}

fn parameters(tool: &Value) -> &Value {
    tool.get("parameters")
        .or_else(|| tool.get("parametersJsonSchema"))
        .unwrap_or(&tool["parameters_json_schema"])
}

fn print_tools(body: &Value) {
    for tool in tools(body) {
        let params = parameters(tool);
        let properties: Vec<_> = params["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, schema)| (name, schema["type"].as_str()))
            .collect();
        println!(
            "  function {:?}: properties={properties:?}, required={}",
            tool["name"].as_str(),
            params["required"]
        );
    }
}

/// Use only a path argument advertised by this build. An unknown required schema stays a failure
/// with the advertised names and types in the log.
fn read_call(body: &Value, note: &str) -> Option<Value> {
    let tool = tools(body).find(|tool| tool["name"] == READ_TOOL)?;
    let params = parameters(tool);
    let (path_arg, _) = params["properties"]
        .as_object()?
        .iter()
        .find(|(name, schema)| {
            let normalized = name.replace('_', "").to_ascii_lowercase();
            matches!(
                normalized.as_str(),
                "path" | "filepath" | "absolutepath" | "absolutefilepath" | "targetfile"
            ) && schema["type"]
                .as_str()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("string"))
        })?;
    let mut args = json!({});
    args[path_arg.as_str()] = json!(note);
    for required in items(&params["required"]) {
        let name = required.as_str()?;
        if name == "toolSummary" {
            args[name] = json!("Read the attached UTF-8 note");
        } else if name != path_arg.as_str() {
            return None;
        }
    }
    Some(json!({"name": READ_TOOL, "args": args}))
}

/// The newest turn must return a functionResponse to the one read_file we sent. Gemini may omit
/// function IDs. In that case match the echoed functionCall and its exact arguments in history.
fn matching_result<'a>(body: &'a Value, sent: &Value) -> Option<&'a Value> {
    let contents = body["contents"].as_array()?;
    let call_at = contents.iter().rposition(|content| {
        items(&content["parts"])
            .any(|part| !wire_field(part, "functionCall", "function_call").is_null())
    })?;
    let call = items(&contents[call_at]["parts"])
        .map(|part| wire_field(part, "functionCall", "function_call"))
        .find(|call| !call.is_null())?;
    if call["name"] != sent["name"] || call["args"] != sent["args"] {
        return None;
    }
    contents[call_at + 1..]
        .iter()
        .flat_map(|content| items(&content["parts"]))
        .map(|part| wire_field(part, "functionResponse", "function_response"))
        .find(|result| result["name"] == sent["name"] && result["id"] == call["id"])
}

struct Draft {
    core: Core,
    tab: Value,
    requests: Receiver<Request>,
    checkout: PathBuf,
    entered_at: Arc<OnceLock<Instant>>,
    warmup_seen: bool,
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
    fn open(read: Option<&str>, completion: bool) -> Self {
        let vendor = std::env::var_os("ADE_ANTIGRAVITY").expect("the hosted carrier sets it");
        let mut core = Core::start("agy", Path::new(&vendor));
        // Same API-key mode and onboarded scratch settings as antigravity_real.rs.
        let home = core.root.join("home/.gemini/antigravity-cli");
        fs::create_dir_all(home.join("cache")).unwrap();
        let settings = json!({"modelProvider": "gemini", "colorScheme": "dark",
            "toolPermission": "request-review", "allowNonWorkspaceAccess": false});
        fs::write(home.join("settings.json"), settings.to_string()).unwrap();
        let seen = json!({"consumerOnboardingComplete": true,
            "enterpriseOnboardingComplete": false, "onboardingComplete": true});
        fs::write(home.join("cache/onboarding.json"), seen.to_string()).unwrap();
        let account = core.write(
            "account.register",
            json!({"client": "antigravity", "path": home, "kind": "api_key"}),
        )["account"]["id"]
            .clone();
        let project = core.project("antigravity-attachments");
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
        for relative in [PHOTO, NOTE] {
            let ignored = Command::new("git")
                .current_dir(&checkout)
                .args(["check-ignore", "-v", "--", relative])
                .output()
                .unwrap();
            assert!(
                ignored.status.success() && ignored.stdout.starts_with(b".adehq/.gitignore:1:*\t"),
                "{relative} must be ignored by the worktree's .adehq/.gitignore"
            );
            println!("git ignored {relative} via the worktree's .adehq/.gitignore");
        }
        assert!(!checkout.join(MISSING).exists());

        let target = read.map(|file| checkout.join(file).into_os_string().into_string().unwrap());
        let (send, requests) = mpsc::channel();
        let entered_at = Arc::new(OnceLock::<Instant>::new());
        let entered_at_for_model = Arc::clone(&entered_at);
        let read_sent = AtomicBool::new(false);
        stand_in::start(move |request| {
            let call = target.as_deref().and_then(|path| {
                let marker = if path.ends_with(PHOTO) {
                    IMAGE_AFTER
                } else {
                    READ_NOTE
                };
                (entered_at_for_model
                    .get()
                    .is_some_and(|at| request.at >= *at)
                    && generate(&request)
                    && user_text_contains(&request.body, marker)
                    && user_text_contains(&request.body, path))
                .then(|| read_call(&request.body, path))
                .flatten()
            });
            let _ = send.send(request);
            if let Some(call) = call
                && !read_sent.swap(true, Ordering::Relaxed)
            {
                println!(
                    "Gemini stand-in emitted one {READ_TOOL} call for the synthetic attachment"
                );
                json!({"functionCall": call})
            } else {
                json!({"text": "the attachment stand-in's answer"})
            }
        });

        let started = core.write(
            "agent.start",
            json!({
                "project_id": project, "role": {"key": "agent", "title": "Agent"},
                "client": "antigravity", "account_id": account, "prompt": WARMUP,
                "cwd": {"kind": "worktree", "worktree_id": worktree["id"]},
                "profile": {"permission": "default"}, "size": {"cols": 180, "rows": 42}
            }),
        );
        let tab = started["terminal"]["id"].clone();
        assert_eq!(core.tab(&tab)["cwd"], worktree["path"]);
        core.until("Antigravity warm-up ends in the worktree", |core| {
            let terminal = core.tab(&tab);
            (terminal["agent"]["session"]["verification"] == "verified"
                && terminal["agent"]["state"] == "waiting_input")
                .then_some(())
        });
        let mut draft = Self {
            core,
            tab,
            requests,
            checkout,
            entered_at,
            warmup_seen: false,
        };
        draft.observe_draft();
        assert!(draft.warmup_seen, "real Antigravity warm-up reached Gemini");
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

    fn wait_for_draft_screen(&mut self, words: &[&str]) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let screen = self.core.screen(&self.tab);
            if words.iter().all(|word| screen.contains(word)) || Instant::now() >= deadline {
                return screen;
            }
            let poll = deadline.min(Instant::now() + Duration::from_millis(200));
            while self.request(poll, None).is_some() {}
        }
    }

    fn show(&mut self, label: &str, words: &[&str]) {
        let screen = self.wait_for_draft_screen(words);
        println!("{label}:\n{screen}");
        for word in words {
            assert!(screen.contains(word), "{label} did not show {word:?}");
        }
    }

    fn request(&mut self, deadline: Instant, enter: Option<Instant>) -> Option<(Request, bool)> {
        let request = match self
            .requests
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => panic!("Gemini request journal disconnected"),
        };
        let after_enter = enter.is_some_and(|at| request.at >= at);
        let phase = if after_enter {
            "after Enter"
        } else {
            "before Enter"
        };
        let markers: Vec<_> = DRAFT_MARKERS
            .iter()
            .copied()
            .filter(|&marker| contains_text(&request.body, marker))
            .collect();
        let media = media_count(&request.body);
        let results: Vec<_> = items(&request.body["contents"])
            .flat_map(|content| items(&content["parts"]))
            .map(|part| wire_field(part, "functionResponse", "function_response"))
            .filter_map(|result| result["name"].as_str())
            .collect();
        println!(
            "Gemini {} {phase}: {media} media parts, media body={}, {} bytes, draft markers={markers:?}, function responses={results:?}",
            request.path, request.media_body, request.body_bytes
        );
        if generate(&request) {
            assert!(
                request.body["contents"].is_array(),
                "Gemini generation request must decode"
            );
            self.warmup_seen |= user_text_contains(&request.body, WARMUP);
        }
        if !after_enter {
            assert!(
                !request.non_json_body && !request.media_body && media == 0 && markers.is_empty(),
                "a request before Enter contained draft data, media, or an unrecognized body"
            );
        }
        Some((request, after_enter))
    }

    fn observe_draft(&mut self) {
        let deadline = Instant::now() + OBSERVE;
        while self.request(deadline, None).is_some() {}
    }

    fn submit(&mut self, marker: &str, note: Option<&str>) -> (Value, Option<Value>) {
        self.observe_draft();
        println!("Draft observation complete. Pressing Enter.");
        let enter = Instant::now();
        self.entered_at.set(enter).expect("one press of Enter");
        self.core.types(&self.tab, "\r");
        let mut deadline = enter + WAIT;
        let (mut first, mut continuation, mut call) = (None, None, None);
        while let Some((request, after_enter)) = self.request(deadline, Some(enter)) {
            if !after_enter || !generate(&request) {
                continue;
            }
            if let Some(result) = call
                .as_ref()
                .and_then(|call| matching_result(&request.body, call))
            {
                assert!(
                    continuation.is_none(),
                    "duplicate response to the one note read"
                );
                continuation = Some(result.clone());
                deadline = Instant::now() + OBSERVE;
            } else if contains_text(&request.body, marker) {
                assert!(
                    first.is_none(),
                    "multiple Gemini generation requests carried the draft"
                );
                if let Some(note) = note {
                    print_tools(&request.body);
                    call = read_call(&request.body, note);
                }
                first = Some(request.body);
                if call.is_none() {
                    deadline = Instant::now() + OBSERVE;
                }
            }
        }
        if first.is_none() || (call.is_some() && continuation.is_none()) {
            println!("Terminal after Enter:\n{}", self.core.screen(&self.tab));
        }
        let first = first.expect("one Gemini request with the draft marker after Enter");
        println!("No image or draft marker reached the stand-in before Enter");
        println!("Exactly one first Gemini request carried the draft after Enter");
        (first, continuation)
    }
}

fn quoted(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// Decode the one-row fixture even if the client rewrites it as another RGB or RGBA PNG.
fn check_png_pixels(png: &[u8]) {
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG signature");
    let mut chunks = &png[8..];
    let mut compressed = Vec::new();
    let mut channels = None;
    let mut ended = false;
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
            b"IEND" => {
                assert!(data.is_empty(), "empty PNG IEND");
                ended = true;
                break;
            }
            _ => {}
        }
        chunks = &chunks[chunk.len()..];
    }
    assert!(ended, "complete PNG through IEND");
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

#[test]
#[ignore = "needs the two official Antigravity CLI builds and the ADE-1206 hosted carrier"]
fn ignored_png_is_in_gemini_after_enter() {
    println!("Through the real ADE core: Antigravity ignored PNG paste");
    let mut draft = Draft::open(Some(PHOTO), false);
    draft.paste(&format!("{IMAGE_BEFORE} "));
    let photo = draft.path(PHOTO);
    draft.paste(&photo);
    draft.paste(&format!(" {IMAGE_AFTER}"));
    draft.show("image draft", &[IMAGE_BEFORE, IMAGE_AFTER]);

    let (first, response) = draft.submit(IMAGE_AFTER, Some(&photo));
    if let Some(result) = response {
        println!(
            "Gemini read_file returned {} media parts, PNG bytes={}, PNG data URL={}",
            media_count(&result),
            contains_text(&result, PNG),
            contains_text(&result, "data:image/png;base64,")
        );
        println!(
            "Gemini read_file response keys: {:?}",
            result["response"]
                .as_object()
                .map(|obj| obj.keys().collect::<Vec<_>>())
        );
    } else {
        println!("No matching read_file response for the PNG");
    }

    assert!(user_text_contains(&first, IMAGE_BEFORE));
    assert!(user_text_contains(&first, IMAGE_AFTER));
    let media: Vec<_> = user_parts(&first)
        .filter(|part| is_media_part(part))
        .collect();
    for part in &media {
        let data = inline_data(part);
        let referenced = !file_data(part).is_null();
        println!(
            "Gemini draft media: inline={}, reference={referenced}, mime={:?}, base64 characters={:?}",
            !data.is_null(),
            wire_field(data, "mimeType", "mime_type").as_str(),
            data["data"].as_str().map(str::len)
        );
    }
    println!(
        "Image path remained in the user text: {}",
        user_text_contains(&first, &photo)
    );
    assert_eq!(media.len(), 1, "submitted user turn must contain one image");
    let data = inline_data(media[0]);
    assert_eq!(wire_field(data, "mimeType", "mime_type"), "image/png");
    let png = STANDARD
        .decode(data["data"].as_str().expect("inline PNG bytes"))
        .unwrap();
    check_png_pixels(&png);
    println!("Gemini received a 3x1 PNG with all three fixture pixels");
}

#[test]
#[ignore = "needs the two official Antigravity CLI builds and the ADE-1206 hosted carrier"]
fn quoted_ignored_note_is_read_by_antigravity_after_enter_including_numbered_lines() {
    println!("Through the real ADE core: Antigravity read of an ignored UTF-8 note");
    let mut draft = Draft::open(Some(NOTE), false);
    let note = draft.path(NOTE);
    let quoted_note = quoted(&note);
    draft.paste(&quoted_note);
    draft.paste(&format!(" {READ_NOTE}"));
    draft.show("UTF-8 file draft", &[&note, READ_NOTE]);

    let (first, response) = draft.submit(READ_NOTE, Some(&note));
    assert!(
        user_text_contains(&first, &quoted_note),
        "the quoted note path must arrive as user text"
    );
    assert_eq!(media_count(&first), 0);
    assert!(
        read_call(&first, &note).is_some(),
        "Gemini must advertise a usable read_file path schema"
    );
    let result =
        response.expect("the client's Gemini functionResponse must match the one read_file call");
    let payload = &result["response"];
    assert!(
        payload.is_object(),
        "read_file must return a Gemini response object"
    );
    assert!(
        payload["error"].is_null() && payload["isError"] != true && payload["is_error"] != true,
        "Antigravity returned an error from read_file: {payload}"
    );
    let complete = if std::env::var("VERSION").as_deref() == Ok("1.5.32") {
        let output = payload["output"].as_str().expect("numbered note output");
        let mut lines = output.lines();
        assert_eq!(lines.next(), Some("Showing lines 1-2 of 2"));
        for (index, expected) in NOTE_TEXT.lines().enumerate() {
            let prefix = format!("{}: ", index + 1);
            assert_eq!(
                lines.next().and_then(|line| line.strip_prefix(&prefix)),
                Some(expected)
            );
        }
        assert_eq!(lines.next(), Some("(no newline at end of file)"));
        assert!(lines.next().is_none());
        true
    } else {
        contains_text(payload, NOTE_TEXT)
    };
    assert!(
        complete,
        "read_file did not return the complete UTF-8 fixture: {payload}"
    );
    println!(
        "Gemini read_file functionResponse returned all {} fixture bytes",
        NOTE_TEXT.len()
    );
}

#[test]
#[ignore = "needs the two official Antigravity CLI builds and the ADE-1206 hosted carrier"]
fn missing_png_path_stays_text_after_enter() {
    println!("Through the real ADE core: Antigravity missing PNG path");
    let mut draft = Draft::open(None, false);
    let missing = draft.path(MISSING);
    draft.paste(&missing);
    draft.paste(&format!(" {MISSING_AFTER}"));
    draft.show("missing PNG draft", &[&missing, MISSING_AFTER]);

    let (first, _) = draft.submit(MISSING_AFTER, None);
    assert!(
        user_text_contains(&first, &missing),
        "Gemini user text must contain the unresolved path"
    );
    assert_eq!(media_count(&first), 0, "the absent PNG supplies no media");
    println!("Gemini received the missing PNG path as user text");
}

#[test]
#[ignore = "needs the two official Antigravity CLI builds and the ADE-1206 hosted carrier"]
fn file_completion_reports_whether_ignored_files_are_offered() {
    println!("Through the real ADE core: Antigravity @ completion of ignored paths");
    let mut draft = Draft::open(None, true);
    let ignore_status = Command::new("git")
        .current_dir(&draft.checkout)
        .args(["check-ignore", "-q", "--", VISIBLE])
        .status()
        .unwrap();
    assert_eq!(
        ignore_status.code(),
        Some(1),
        "the completion control is unignored"
    );
    assert!(!draft.core.screen(&draft.tab).contains(VISIBLE));

    for key in QUERY.chars() {
        draft.core.types(&draft.tab, &key.to_string());
    }
    draft.wait_for_draft_screen(&[VISIBLE]);
    draft.observe_draft();
    let screen = draft.core.screen(&draft.tab);
    println!("Observed @ completion for {QUERY}:\n{screen}");
    println!("Unignored control offered: {}", screen.contains(VISIBLE));
    println!(
        "Ignored note offered: {}",
        screen.contains("ade1206 заметка.txt")
    );
    println!(
        "Ignored PNG offered: {}",
        screen.contains("ade1206 фото.png")
    );
    while draft.request(Instant::now(), None).is_some() {}
    assert!(
        screen.contains(VISIBLE),
        "the unignored file must appear in the menu"
    );
    println!("No image or draft marker reached the stand-in without Enter");
}
