use super::*;

fn id(suffix: u8) -> Uuid {
    Uuid::from_u128(0x00000000000040008000000000000000 | u128::from(suffix))
}

fn fixture(root: &Path) -> (Runtime, Receiver<Value>, SyncSender<Value>) {
    let (platform, _) = ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(
        root.canonicalize().unwrap(),
    ))
    .unwrap();
    let (send, output) = mpsc::sync_channel(8);
    let (input, receive) = mpsc::sync_channel(8);
    let runtime = Runtime {
        paths: platform.paths,
        path: root.join("queue.json"),
        queue: Queue::default(),
        session: id(9).to_string(),
        init: "init".into(),
        deadline: Instant::now() + Duration::from_secs(1),
        transport: TransportState {
            ready: true,
            ..Default::default()
        },
        send,
        receive,
    };
    (runtime, output, input)
}

fn submit(id: Uuid, text: &str) -> DialogueTurnAction {
    DialogueTurnAction::Submit {
        id,
        text: text.into(),
    }
}

#[test]
fn admission_preserves_fifo_and_retries_the_same_receipt() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    runtime.action(&submit(id(1), "first\nline")).unwrap();
    runtime.action(&submit(id(2), "second")).unwrap();
    runtime.action(&submit(id(1), "first\nline")).unwrap();
    assert!(runtime.action(&submit(id(1), "changed")).is_err());
    runtime.tick(None, false).unwrap();
    let written = output.try_recv().unwrap();
    assert_eq!(written["uuid"], id(1).to_string());
    assert_eq!(written["message"]["content"], "first\nline");
    assert_eq!(
        Queue::load(&runtime.path).unwrap().0[0].view.state,
        State::Submitting
    );
    runtime
        .frame(&json!({
            "type":"user", "uuid":id(1), "session_id":id(9), "isReplay":true,
        }))
        .unwrap();
    runtime.frame(&json!({
        "type":"control_request", "request_id":"approval",
        "request":{"subtype":"can_use_tool", "tool_name":"Read", "input":{"file_path":"notes.md"}}
    })).unwrap();
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
    runtime
        .action(&DialogueTurnAction::Decide {
            request_id: "approval".into(),
            allow: true,
        })
        .unwrap();
    assert_eq!(
        output.try_recv().unwrap()["response"]["response"]["behavior"],
        "allow"
    );
    runtime
        .frame(&json!({
            "type":"result", "session_id":id(9), "subtype":"success", "user_message_uuid":id(2),
        }))
        .unwrap();
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());
    runtime
        .frame(&json!({
            "type":"result", "session_id":id(9), "subtype":"success", "user_message_uuid":id(1),
        }))
        .unwrap();
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
}

#[test]
fn uncertain_vendor_write_holds_the_queue_until_reconciled() {
    let root = tempfile::tempdir().unwrap();
    let (mut runtime, output, _frames) = fixture(root.path());
    runtime.action(&submit(id(1), "first")).unwrap();
    runtime.action(&submit(id(2), "second")).unwrap();
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(1).to_string());

    let mut recovered = Queue::load(&runtime.path).unwrap();
    recovered.recover(None);
    assert_eq!(recovered.0[0].view.state, State::Unknown);
    runtime.queue = recovered;
    runtime.tick(None, false).unwrap();
    assert!(output.try_recv().is_err());

    let transcript = root.path().join("transcript.jsonl");
    fs::write(
        &transcript,
        format!("{}\n", json!({"type":"user", "uuid":id(1)})),
    )
    .unwrap();
    runtime.queue.recover(Some(&transcript));
    assert_eq!(runtime.queue.0[0].view.state, State::Interrupted);
    runtime.tick(None, false).unwrap();
    assert_eq!(output.try_recv().unwrap()["uuid"], id(2).to_string());
}
