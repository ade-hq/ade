#![allow(
    dead_code,
    reason = "this probe uses part of the shared service harness"
)]
mod service_helpers;

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_core::{
    claude::{
        Confirmation, LaunchAccount, LaunchPlan, LaunchRequest, SessionStartEvidence, StartSource,
    },
    store::{
        Change, EndReason, GenerationRecord, GenerationState, Store, TerminalRecord, UnitKind,
    },
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::AdapterVerification,
        common::Size,
        terminals::{Shell, State, Survivors},
    },
};
use ade_platform::{
    BootId, Environment, IpcStream, Platform,
    fake::{self, Event, FakeConfig},
};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use service_helpers::Core;

const VOICE: &str = "supertonic-3-m1";
const PACK: &str = "m1-int8-2026-05-11-sherpa-2.0.4";
const LICENCE: &str = "aafc6e32416a594460b32413efc49d7fe4ce6d46";
const BOUND: Duration = Duration::from_secs(5);
const NOTICE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/speech-runtime.txt"));

fn greet(core: &Core, connection: &mut dyn IpcStream) {
    let mut hello = service_helpers::hello();
    hello["features"] = json!(["agents", "speech"]);
    core.write(connection, &hello);
    let welcome = core.read(connection);
    assert_eq!(welcome["t"], "welcome");
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("speech"))
    );
    core.wait_initialized(connection);
}

fn library_name() -> &'static str {
    match ade_platform::host_os() {
        ade_platform::HostOs::Macos => "libsherpa-onnx-c-api.dylib",
        ade_platform::HostOs::Windows => "sherpa-onnx-c-api.dll",
        ade_platform::HostOs::Linux => "libsherpa-onnx-c-api.so",
    }
}

fn seed_pack(pack: &Path) {
    fs::create_dir_all(pack.join("runtime/lib")).unwrap();
    fs::create_dir_all(pack.join("model")).unwrap();
    for name in [
        "duration_predictor.int8.onnx",
        "text_encoder.int8.onnx",
        "vector_estimator.int8.onnx",
        "vocoder.int8.onnx",
        "tts.json",
        "unicode_indexer.bin",
        "voice.bin",
    ] {
        fs::write(pack.join("model").join(name), b"fixture").unwrap();
    }
    fs::write(pack.join("runtime/lib").join(library_name()), b"fixture").unwrap();
    fs::write(pack.join("licence-revision"), LICENCE).unwrap();
    fs::write(pack.join("THIRD-PARTY-NOTICES.txt"), NOTICE).unwrap();
}

fn seed_reply(platform: &Platform, vendor: &Path, text: &str) -> String {
    seed_reply_with_completion(platform, vendor, text, true).0
}

fn seed_reply_with_completion(
    platform: &Platform,
    vendor: &Path,
    text: &str,
    complete: bool,
) -> (String, PathBuf, Value) {
    let terminal_id = Uuid::now_v7().to_string();
    let role = Uuid::now_v7().to_string();
    let session = Uuid::now_v7().to_string();
    let day = vendor.join("sessions/2027/01/01");
    fs::create_dir_all(&day).unwrap();
    let vendor = vendor.canonicalize().unwrap();
    let file = day.join(format!("rollout-2027-01-01T00-00-00-{session}.jsonl"));
    let rows = [
        json!({"type":"session_meta","payload":{"id":session}}),
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"root","root_turn_id":"root"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":text}]}}),
    ];
    let completion = json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"root","root_turn_id":"root","last_agent_message":text}});
    let mut transcript = fs::File::create(&file).unwrap();
    for row in rows {
        writeln!(transcript, "{row}").unwrap();
    }
    if complete {
        writeln!(transcript, "{completion}").unwrap();
    }
    let cwd = platform.paths.canonicalize(&vendor).unwrap();
    let terminal = TerminalRecord {
        id: terminal_id.clone(),
        project_id: None,
        worktree_id: None,
        cwd: vendor.display().to_string(),
        cwd_canonical: cwd.clone(),
        shell: Shell {
            program: "codex".into(),
            args: Vec::new(),
        },
        env_names: Vec::new(),
        title_user: None,
        size: Size { cols: 80, rows: 24 },
        state: State::Exited,
        generation: 1,
        position: 0,
        created_at: 0,
        updated_at: 0,
        closed_at: None,
    };
    let generation = GenerationRecord {
        terminal_id: terminal_id.clone(),
        n: 1,
        op_id: None,
        state: GenerationState::Ended,
        boot: BootId::Known("fixture".into()),
        process: None,
        tree: None,
        unit_kind: UnitKind::Unknown,
        cwd_canonical: cwd,
        core_instance: Uuid::now_v7().to_string(),
        started_at: 0,
        ended_at: Some(1),
        end_reason: Some(EndReason::Exited),
        exit_status: None,
        forced: Some(false),
        final_seq: Some(0),
        survivors: Survivors::None,
    };
    let account = LaunchAccount {
        account_id: Uuid::now_v7().to_string(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::ApiKey,
        program: "codex".into(),
        home: Some(vendor.clone()),
        client_version: Some("0.178.0".into()),
    };
    let mut plan = LaunchPlan::build_codex(
        LaunchRequest {
            terminal_id: &terminal_id,
            role_id: &role,
            generation: 1,
            cwd: &vendor,
            owner_home: &vendor,
            account: &account,
            resume: None,
            model: None,
            effort: None,
            prompt: None,
            title: "Speech fixture",
            forwarder: Path::new("ade-core"),
            generation_dir: &vendor,
        },
        Environment::new(),
        0,
    )
    .unwrap();
    plan.recorded["account_id"] = Value::Null;
    plan.generation.binding.session.id = Some(session.clone());
    plan.generation.binding.session.verification = AdapterVerification::Verified;
    plan.generation.confirmation = Some(Confirmation::Confirmed(SessionStartEvidence {
        generation: 1,
        source: StartSource::Startup,
        session_id: session,
        transcript_path: Some(file.clone()),
    }));
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    store
        .apply(&[
            Change::PutTerminal(&terminal),
            Change::PutGeneration(&generation),
        ])
        .unwrap();
    store.put_claude_plan(&terminal_id, &plan).unwrap();
    (terminal_id, file, completion)
}

fn read_frame(core: &Core, connection: &mut dyn IpcStream) -> (u8, Vec<u8>) {
    read_frame_with_bound(core, connection, BOUND)
}

fn read_frame_with_bound(
    core: &Core,
    connection: &mut dyn IpcStream,
    bound: Duration,
) -> (u8, Vec<u8>) {
    core.runtime.block_on(async {
        tokio::time::timeout(bound, async {
            let bytes = connection.read_u32().await.unwrap() as usize;
            assert!((1..=4_194_305).contains(&bytes));
            let tag = connection.read_u8().await.unwrap();
            let mut payload = vec![0; bytes - 1];
            connection.read_exact(&mut payload).await.unwrap();
            (tag, payload)
        })
        .await
        .unwrap()
    })
}

fn assert_private(root: &Path, at: &Path, marker: &[u8]) {
    for entry in fs::read_dir(at).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            assert_private(root, &entry.path(), marker);
        } else if kind.is_file() {
            let mut file = fs::File::open(entry.path()).unwrap();
            let mut buffer = vec![0; 64 * 1024 + marker.len() - 1];
            let mut prefix = 0;
            loop {
                let read = file.read(&mut buffer[prefix..]).unwrap();
                if read == 0 {
                    break;
                }
                let end = read + prefix;
                assert!(
                    !buffer[..end]
                        .windows(marker.len())
                        .any(|window| window == marker),
                    "speech input persisted in {}",
                    entry.path().strip_prefix(root).unwrap().display(),
                );
                prefix = end.min(marker.len() - 1);
                buffer.copy_within(end - prefix..end, 0);
            }
        }
    }
}

#[test]
fn speech_requires_assent_explicit_download_and_a_verified_reply() {
    let temp = tempfile::tempdir().unwrap();
    let (platform, machine) = fake::platform(FakeConfig::new(temp.path())).unwrap();
    let data = platform.paths.dirs().data.clone();
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    greet(&core, &mut *connection);
    let rows = core.request(&mut *connection, 2, "speech.state", json!({}));
    assert_eq!(rows["result"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(
        rows["result"]["rows"][0]["download_bytes"],
        rows["result"]["rows"][1]["download_bytes"]
    );
    let refused = core.request(
        &mut *connection,
        3,
        "speech.download",
        json!({"voice":VOICE, "licence_revision":"0".repeat(40)}),
    );
    assert_eq!(refused["error"]["details"]["reason"], "licence_required");
    let spoof = core.request(
        &mut *connection,
        4,
        "speech.speak",
        json!({"text":"read me"}),
    );
    assert_eq!(spoof["ok"], false);
    assert!(!data.join("runtime/speech").exists());
    core.stop(&mut *connection);
}

#[test]
fn speech_streams_first_sentence_and_keeps_the_input_out_of_core_data() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("core");
    let (platform, machine) = fake::platform(FakeConfig::new(root.clone())).unwrap();
    let data = platform.paths.dirs().data.clone();
    let marker = format!(
        "syntheticspeech{}",
        Uuid::now_v7()
            .as_simple()
            .to_string()
            .chars()
            .map(|letter| letter
                .to_digit(10)
                .map_or(letter, |digit| char::from(b'g' + digit as u8)))
            .collect::<String>()
    );
    let utterance = format!(
        "{} The final sentence is here.",
        "The build passed ".repeat(500)
    );
    let text = format!("{marker}. {utterance}");
    let terminal = seed_reply(&platform, &temp.path().join("vendor"), &text);
    let pack = data.join("runtime/speech").join(PACK);
    seed_pack(&pack);
    let received = Arc::new(Mutex::new(Vec::<String>::new()));
    let heard = received.clone();
    machine.register_program(
        ade_platform::own_exe().unwrap(),
        Arc::new(move |process, args| {
            assert_eq!(args.len(), 2);
            assert_eq!(args[0], "--speech-helper");
            assert_eq!(
                Path::new(&args[1]),
                pack.join("runtime/lib").join(library_name())
            );
            assert!(
                process
                    .environment()
                    .names()
                    .all(|name| name == "LD_LIBRARY_PATH")
            );
            let mut bytes = Vec::new();
            while let Ok(event) = process.next_event(true, BOUND) {
                match event {
                    Event::Input(chunk) => bytes.extend(chunk),
                    Event::Tick => continue,
                    _ => return,
                }
                if bytes.len() < 3 {
                    continue;
                }
                let end = 3 + usize::from(u16::from_be_bytes([bytes[1], bytes[2]]));
                if bytes.len() < end {
                    continue;
                }
                heard
                    .lock()
                    .unwrap()
                    .push(String::from_utf8(bytes[3..end].to_vec()).unwrap());
                bytes.drain(..end);
                if process.write_out(&44u32.to_be_bytes()).is_err()
                    || process.write_out(&[0; 44]).is_err()
                {
                    return;
                }
            }
        }),
    );
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    greet(&core, &mut *connection);
    let page = core.request(
        &mut *connection,
        2,
        "dialogue.read",
        json!({"terminal_id":terminal}),
    );
    let reply = &page["result"]["speech_replies"][0];
    assert!(reply.is_object(), "a completed root turn has a reference");
    assert_eq!(page["result"]["items"][0]["truncated"], true);
    let mut stale = reply.clone();
    stale["generation"] = json!(2);
    let refused = core.request(&mut *connection, 3, "speech.speak", json!({"reply":stale}));
    assert_eq!(refused["error"]["details"]["reason"], "reply_unavailable");
    let job = core.request(&mut *connection, 4, "speech.speak", json!({"reply":reply}));
    let id = &job["result"]["job_id"];
    assert!(id.is_string());
    let mut sentences = 0;
    // Wait for each audio frame before asking for another sentence.
    for request in 5..101 {
        core.write(
            &mut *connection,
            &json!({"t":"req","id":request,"op":"speech.next","args":{"job_id":id}}),
        );
        loop {
            let (tag, payload) = read_frame(&core, &mut *connection);
            if tag == 1 {
                assert_eq!(payload.len(), 16 + 44);
                sentences += 1;
                assert_eq!(received.lock().unwrap().len(), sentences);
                break;
            }
            let event: Value = serde_json::from_slice(&payload).unwrap();
            assert_ne!(event["data"]["state"], "failed");
            if event["data"]["state"] == "done" {
                assert!(sentences > 1);
                assert!(
                    received
                        .lock()
                        .unwrap()
                        .last()
                        .unwrap()
                        .ends_with("The final sentence is here.")
                );
                drop(connection);
                assert_private(&root, &root, marker.as_bytes());
                let mut control = core.connect();
                greet(&core, &mut *control);
                core.stop(&mut *control);
                let mut restarted =
                    Core::start(machine.another_instance(), machine.another_instance());
                let mut connection = restarted.connect();
                greet(&restarted, &mut *connection);
                assert_private(&root, &root, marker.as_bytes());
                restarted.stop(&mut *connection);
                return;
            }
        }
    }
    panic!("a bounded reply never completed");
}

#[test]
fn speech_reference_arrives_with_the_recorded_completion_and_is_bound_to_its_reply() {
    let temp = tempfile::tempdir().unwrap();
    let (platform, machine) = fake::platform(FakeConfig::new(temp.path().join("core"))).unwrap();
    let vendor = temp.path().join("vendor");
    let (terminal, file, completion) =
        seed_reply_with_completion(&platform, &vendor, "The build passed.", false);
    let foreign = seed_reply(&platform, &vendor, "The build passed.");
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    greet(&core, &mut *connection);

    let page = core.request(
        &mut *connection,
        2,
        "dialogue.read",
        json!({"terminal_id":terminal}),
    );
    assert_eq!(page["result"]["items"].as_array().unwrap().len(), 1);
    assert!(page["result"]["speech_replies"].is_null());
    writeln!(
        fs::OpenOptions::new().append(true).open(file).unwrap(),
        "{completion}"
    )
    .unwrap();

    let delta = core.request(
        &mut *connection,
        3,
        "dialogue.read",
        json!({"terminal_id":terminal, "after": page["result"]["end"]}),
    );
    let mut reply = delta["result"]["speech_replies"][0].clone();
    assert_eq!(reply["terminal_id"], terminal);
    reply["terminal_id"] = json!(foreign);
    let refused = core.request(&mut *connection, 4, "speech.speak", json!({"reply":reply}));
    assert_eq!(refused["error"]["details"]["reason"], "reply_unavailable");
    core.stop(&mut *connection);
}

#[test]
fn speech_stop_and_replacement_end_the_previous_helper() {
    use std::{sync::mpsc, time::Instant};

    let temp = tempfile::tempdir().unwrap();
    let (platform, machine) = fake::platform(FakeConfig::new(temp.path().join("core"))).unwrap();
    seed_pack(&platform.paths.dirs().data.join("runtime/speech").join(PACK));
    let terminal = seed_reply(&platform, &temp.path().join("vendor"), "The build passed.");
    let (started, helpers) = mpsc::channel();
    machine.register_program(
        ade_platform::own_exe().unwrap(),
        Arc::new(move |process, args| {
            assert_eq!(args[0], "--speech-helper");
            if matches!(process.next_event(true, BOUND), Ok(Event::Input(_))) {
                let _ = started.send(process.pid());
                // Keep the render blocked until Stop or replacement kills the process.
                let _ = process.next_event(false, Duration::from_secs(30));
            }
        }),
    );
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    greet(&core, &mut *connection);
    let page = core.request(
        &mut *connection,
        2,
        "dialogue.read",
        json!({"terminal_id":terminal}),
    );
    let args = json!({"reply":page["result"]["speech_replies"][0]});
    let first = core.request(&mut *connection, 3, "speech.speak", args.clone());
    assert_eq!(first["ok"], true, "{first}");
    let first = &first["result"];

    let request_sentence = |connection: &mut dyn IpcStream, request: u32, job: &Value| {
        core.write(
            connection,
            &json!({"t":"req","id":request,"op":"speech.next","args":{"job_id":job["job_id"]}}),
        );
        let mut prepared = false;
        let mut accepted = false;
        for _ in 0..2 {
            let frame = core.read(connection);
            if frame["id"] == request {
                assert_eq!(frame["ok"], true, "{frame}");
                accepted = true;
            } else {
                assert_eq!(frame["name"], "speech.job", "{frame}");
                assert_eq!(frame["data"]["job_id"], job["job_id"], "{frame}");
                assert_eq!(frame["data"]["state"], "preparing", "{frame}");
                prepared = true;
            }
        }
        assert!(prepared && accepted);
        let pid = helpers.recv_timeout(BOUND).unwrap();
        assert!(machine.identity_of(pid).is_some());
        pid
    };
    let wait_exit = |pid| {
        let deadline = Instant::now() + BOUND;
        while machine.identity_of(pid).is_some() {
            assert!(Instant::now() < deadline, "speech helper {pid} still lives");
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    let first_pid = request_sentence(&mut *connection, 4, first);
    let second = cancel_transition(&core, &mut *connection, 5, "speech.speak", args, first);
    wait_exit(first_pid);
    let second_pid = request_sentence(&mut *connection, 6, &second);
    assert_ne!(first_pid, second_pid);
    cancel_transition(
        &core,
        &mut *connection,
        7,
        "speech.stop",
        json!({"job_id":second["job_id"]}),
        &second,
    );
    wait_exit(second_pid);
    core.stop(&mut *connection);
}

#[cfg(feature = "test-loopback")]
fn native_sentence(
    core: &Core,
    connection: &mut dyn IpcStream,
    job: &Value,
    request: u32,
) -> Vec<u8> {
    use std::time::Instant;

    core.write(
        connection,
        &json!({"t":"req","id":request,"op":"speech.next","args":{"job_id":job["job_id"]}}),
    );
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut sentence = Vec::new();
    let mut expected = None;
    let mut accepted = false;
    while !accepted || expected != Some(sentence.len()) {
        let (tag, payload) = read_frame_with_bound(
            core,
            connection,
            deadline
                .checked_duration_since(Instant::now())
                .expect("sentence deadline"),
        );
        if tag == 1 {
            assert!(payload.len() > 16);
            assert_eq!(
                u32::from_be_bytes(payload[4..8].try_into().unwrap()),
                job["stream_id"].as_u64().unwrap() as u32
            );
            sentence.extend_from_slice(&payload[16..]);
            assert!(sentence.len() <= expected.expect("binary frames follow the byte count"));
        } else {
            assert_eq!(tag, 0);
            let event: Value = serde_json::from_slice(&payload).unwrap();
            if event["id"] == request {
                assert_eq!(event["ok"], true, "{event}");
                accepted = true;
            } else if event["name"] == "speech.job" {
                assert_eq!(event["data"]["job_id"], job["job_id"]);
                match event["data"]["state"].as_str() {
                    Some("preparing") => {}
                    Some("streaming") => {
                        let bytes = event["data"]["bytes"].as_u64().unwrap() as usize;
                        assert!((45..=2_097_152).contains(&bytes));
                        assert!(expected.replace(bytes).is_none());
                    }
                    _ => panic!("expected speech audio: {event}"),
                }
            }
        }
    }
    assert_eq!(&sentence[..4], b"RIFF");
    assert_eq!(&sentence[36..40], b"data");
    assert!(sentence[44..].iter().any(|byte| *byte != 0));
    sentence
}

#[cfg(feature = "test-loopback")]
fn native_terminal_event(core: &Core, connection: &mut dyn IpcStream, job: &Value, state: &str) {
    let event = core.read_with_timeout(connection, Duration::from_secs(40));
    assert_eq!(event["name"], "speech.job", "{event}");
    assert_eq!(event["data"]["job_id"], job["job_id"], "{event}");
    assert_eq!(event["data"]["state"], state, "{event}");
}

fn cancel_transition(
    core: &Core,
    connection: &mut dyn IpcStream,
    request: u32,
    op: &str,
    args: Value,
    previous: &Value,
) -> Value {
    core.write(
        connection,
        &json!({"t":"req","id":request,"op":op,"args":args}),
    );
    let mut response = None;
    let mut cancellations = 0;
    for _ in 0..2 {
        let frame = core.read(connection);
        if frame["id"] == request {
            assert_eq!(frame["ok"], true, "{frame}");
            assert!(response.replace(frame["result"].clone()).is_none());
        } else {
            assert_eq!(frame["name"], "speech.job", "{frame}");
            assert_eq!(frame["data"]["job_id"], previous["job_id"], "{frame}");
            assert_eq!(frame["data"]["state"], "cancelled", "{frame}");
            cancellations += 1;
        }
    }
    assert_eq!(cancellations, 1);
    response.unwrap()
}

#[cfg(feature = "test-loopback")]
#[test]
#[ignore = "hosted ADE-1269 vendor pack and WAV artifact probe"]
fn hosted_m1_download_and_samples() {
    use std::{process::Command, time::Instant};

    let artifacts = std::env::var_os("ADE_SPEECH_WAV_DIR").expect("hosted WAV artifact directory");
    let artifacts = Path::new(&artifacts);
    fs::create_dir_all(artifacts).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("core");
    let instance = "speechproof";
    let config = ade_platform::PlatformConfig {
        root_override: Some(root.clone()),
        instance_suffix: Some(instance.into()),
        ..Default::default()
    };
    let platform = ade_platform::native(config.clone()).unwrap();
    let config_dir = platform.paths.dirs().config.clone();
    let projects = temp.path().join("projects");
    for path in [&root, &config_dir, &projects] {
        platform.paths.ensure_private_dir(path).unwrap();
    }
    fs::write(
        config_dir.join("config.toml"),
        format!("config_version = 1\nprojects_root = {}\n", json!(projects)),
    )
    .unwrap();
    let pack = platform.paths.dirs().data.join("runtime/speech").join(PACK);
    let vendor = temp.path().join("vendor");
    let replies = [
        ("m1-en", "en", "The build passed. Version 2.4 is ready."),
        ("m1-ru", "ru", "Сборка завершена в 14:30. Готово 87 %"),
        (
            "m1-mixed",
            "ru",
            "Проверь файл README.md. The release is ready.",
        ),
    ]
    .map(|(name, language, text)| (name, language, seed_reply(&platform, &vendor, text)));

    let mut core = Core::start_with(platform, ade_platform::native(config).unwrap(), move |_| {
        let status = Command::new(env!("CARGO_BIN_EXE_ade-core"))
            .args(["--service", "--test-loopback"])
            .arg(root.join("port.json"))
            .args(["--test-origin", "http://127.0.0.1", "--test-root"])
            .arg(root)
            .args(["--test-instance", instance])
            .status()
            .unwrap();
        assert!(status.success(), "native speech service: {status}");
        Ok(())
    });
    let mut control = core.connect();
    greet(&core, &mut *control);

    let admit = core.request(
        &mut *control,
        2,
        "speech.download",
        json!({"voice":VOICE, "licence_revision":LICENCE}),
    );
    assert_eq!(admit["ok"], true, "{admit}");
    let deadline = Instant::now() + Duration::from_secs(240);
    let mut request = 2;
    loop {
        request += 1;
        let state = core.request(&mut *control, request, "speech.state", json!({}));
        let rows = state["result"]["rows"].as_array().unwrap();
        assert_eq!(rows[0]["status"], rows[1]["status"]);
        match rows[0]["status"].as_str() {
            Some("installed") => break,
            Some("downloading" | "verifying" | "installing") if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(250));
            }
            _ => panic!("voice install reached {}", rows[0]["status"]),
        }
    }
    assert_eq!(
        fs::read(pack.join("THIRD-PARTY-NOTICES.txt")).unwrap(),
        NOTICE
    );

    let mut last_reply = Value::Null;
    let mut playback = core.connect();
    greet(&core, &mut *playback);
    for (name, language, terminal) in replies {
        request += 1;
        let page = core.request(
            &mut *control,
            request,
            "dialogue.read",
            json!({"terminal_id":terminal}),
        );
        let reply = page["result"]["speech_replies"][0].clone();
        assert!(reply.is_object(), "{page}");
        request += 1;
        let admitted = core.request(
            &mut *playback,
            request,
            "speech.speak",
            json!({"reply":reply, "language":language}),
        );
        assert_eq!(admitted["ok"], true, "{admitted}");
        let job = &admitted["result"];
        request += 1;
        let mut combined = native_sentence(&core, &mut *playback, job, request);
        request += 1;
        let second = native_sentence(&core, &mut *playback, job, request);
        assert_eq!(&combined[8..36], &second[8..36]);
        combined.extend_from_slice(&second[44..]);
        native_terminal_event(&core, &mut *playback, job, "done");

        let length = combined.len() as u32;
        combined[4..8].copy_from_slice(&(length - 8).to_le_bytes());
        combined[40..44].copy_from_slice(&(length - 44).to_le_bytes());
        fs::write(artifacts.join(format!("{name}.wav")), combined).unwrap();
        println!("{name}: two speech.speak sentences, {length} WAV bytes");
        last_reply = reply;
    }

    request += 1;
    let admitted = core.request(
        &mut *playback,
        request,
        "speech.speak",
        json!({"reply":last_reply}),
    );
    assert_eq!(admitted["ok"], true, "{admitted}");
    let job = &admitted["result"];
    request += 1;
    native_sentence(&core, &mut *playback, job, request);

    let mut other = core.connect();
    greet(&core, &mut *other);
    request += 1;
    let concurrent = core.request(
        &mut *other,
        request,
        "speech.speak",
        json!({"reply":last_reply}),
    );
    assert_eq!(concurrent["ok"], true, "{concurrent}");
    let concurrent = &concurrent["result"];
    request += 1;
    native_sentence(&core, &mut *other, concurrent, request);
    request += 1;
    cancel_transition(
        &core,
        &mut *other,
        request,
        "speech.stop",
        json!({"job_id":concurrent["job_id"]}),
        concurrent,
    );

    request += 1;
    let replacement = cancel_transition(
        &core,
        &mut *playback,
        request,
        "speech.speak",
        json!({"reply":last_reply}),
        job,
    );
    request += 1;
    let stale = core.request(
        &mut *playback,
        request,
        "speech.next",
        json!({"job_id":job["job_id"]}),
    );
    assert_eq!(
        stale["error"]["details"]["reason"], "job_unavailable",
        "{stale}"
    );
    request += 1;
    native_sentence(&core, &mut *playback, &replacement, request);
    request += 1;
    core.write(
        &mut *control,
        &json!({"t":"req","id":request,"op":"speech.delete","args":{"voice":VOICE}}),
    );
    let deleted = core.read_with_timeout(&mut *control, Duration::from_secs(40));
    assert_eq!(deleted["id"], request, "{deleted}");
    assert_eq!(
        deleted["result"]["rows"][0]["status"], "missing",
        "{deleted}"
    );
    assert_eq!(deleted["result"]["rows"][1]["status"], "missing");
    assert!(!pack.exists());
    native_terminal_event(&core, &mut *playback, &replacement, "cancelled");
    println!(
        "concurrent playback made progress, Stop and replacement cancelled their jobs, and delete drained the active helper and removed the pack"
    );
    core.stop(&mut *control);
}
