#![allow(
    dead_code,
    reason = "this probe uses part of the shared service harness"
)]
mod service_helpers;

use std::{
    fs,
    io::{Read, Write},
    path::Path,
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
}

fn seed_reply(platform: &Platform, vendor: &Path, text: &str) -> String {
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
        json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"root","root_turn_id":"root","last_agent_message":text}}),
    ];
    let mut transcript = fs::File::create(&file).unwrap();
    for row in rows {
        writeln!(transcript, "{row}").unwrap();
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
        transcript_path: Some(file),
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
    terminal_id
}

fn read_frame(core: &Core, connection: &mut dyn IpcStream) -> (u8, Vec<u8>) {
    core.runtime.block_on(async {
        tokio::time::timeout(BOUND, async {
            let bytes = connection.read_u32().await.unwrap() as usize;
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
#[ignore = "hosted ADE-1269 vendor pack and WAV artifact probe"]
fn hosted_m1_download_and_samples() {
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let artifacts = std::env::var_os("ADE_SPEECH_WAV_DIR").expect("hosted WAV artifact directory");
    let artifacts = Path::new(&artifacts);
    fs::create_dir_all(artifacts).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let (platform, machine) = fake::platform(FakeConfig::new(temp.path())).unwrap();
    let pack = platform.paths.dirs().data.join("runtime/speech").join(PACK);
    let mut core = Core::start(platform, machine.another_instance());
    let mut connection = core.connect();
    greet(&core, &mut *connection);

    let admit = core.request(
        &mut *connection,
        2,
        "speech.download",
        json!({"voice":VOICE, "licence_revision":LICENCE}),
    );
    assert_eq!(admit["ok"], true);
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut request = 2;
    loop {
        request += 1;
        let state = core.request(&mut *connection, request, "speech.state", json!({}));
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
    let library = ["lib", "bin", ""]
        .into_iter()
        .map(|dir| pack.join("runtime").join(dir).join(library_name()))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let mut helper = Command::new(env!("CARGO_BIN_EXE_ade-core"));
    helper
        .arg("--speech-helper")
        .arg(&library)
        .current_dir(pack.join("model"))
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if ade_platform::host_os() == ade_platform::HostOs::Linux {
        helper.env("LD_LIBRARY_PATH", library.parent().unwrap());
    }
    let mut child = helper.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();

    // These are the text module's prepared sentences for the three approved samples.
    for (name, sentences) in [
        (
            "m1-en",
            [
                (0, "The build passed."),
                (0, "Version two point four is ready."),
            ],
        ),
        (
            "m1-ru",
            [
                (1, "Сборка завершена в четырнадцать часов тридцать минут."),
                (1, "Готово восемьдесят семь процентов."),
            ],
        ),
        (
            "m1-mixed",
            [
                (1, "Проверь файл ридми точка эм ди."),
                (0, "The release is ready."),
            ],
        ),
    ] {
        let mut combined = Vec::new();
        for (language, sentence) in sentences {
            let length = u16::try_from(sentence.len()).unwrap().to_be_bytes();
            input.write_all(&[language, length[0], length[1]]).unwrap();
            input.write_all(sentence.as_bytes()).unwrap();
            input.flush().unwrap();
            let mut length = [0; 4];
            output.read_exact(&mut length).unwrap();
            let length = u32::from_be_bytes(length) as usize;
            assert!((45..=2_097_152).contains(&length));
            let mut data = vec![0; length];
            output.read_exact(&mut data).unwrap();
            assert_eq!(&data[..4], b"RIFF");
            assert_eq!(&data[36..40], b"data");
            assert!(
                data[44..].iter().any(|byte| *byte != 0),
                "{name} must contain non-silent audio"
            );
            if combined.is_empty() {
                combined = data;
            } else {
                assert_eq!(&combined[8..36], &data[8..36]);
                combined.extend_from_slice(&data[44..]);
            }
        }
        let length = combined.len() as u32;
        combined[4..8].copy_from_slice(&(length - 8).to_le_bytes());
        combined[40..44].copy_from_slice(&(length - 44).to_le_bytes());
        fs::write(artifacts.join(format!("{name}.wav")), combined).unwrap();
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    let deleted = core.request(
        &mut *connection,
        request + 1,
        "speech.delete",
        json!({"voice":VOICE}),
    );
    assert_eq!(deleted["result"]["rows"][0]["status"], "missing");
    assert!(!pack.exists());
    core.stop(&mut *connection);
}
