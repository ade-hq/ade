//! A `Stop` on its way through the forwarder (docs/contracts/tasks.md 3.3): it asks the core
//! first, and the report goes out unless the agent goes on.

use std::sync::Mutex;

use tokio::io::DuplexStream;

use super::*;

/// The core's ends of the connections that the hook opens, in order.
struct Hook(Mutex<Vec<Local<DuplexStream>>>);

impl Hook {
    /// A hook that can connect twice, and the core's ends.
    fn new() -> (Self, [Local<DuplexStream>; 2]) {
        let ends = [(); 2].map(|()| tokio::io::duplex(65_536));
        let [(first, core_first), (second, core_second)] = ends;
        let mine = vec![Local::new(second), Local::new(first)];
        let cores = [Local::new(core_first), Local::new(core_second)];
        (Self(Mutex::new(mine)), cores)
    }

    async fn output(&self, report: &ReportNotification) -> Option<Value> {
        hook_output(report, async || self.0.lock().unwrap().pop()).await
    }
}

fn stop(tasks: Value) -> ReportNotification {
    let payload = json!({
        "hook_event_name": "Stop", "session_id": "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
        "stop_hook_active": false, "background_tasks": tasks,
    });
    ReportNotification {
        t: NotificationTag::Ntf,
        op: ReportOp::Report,
        args: ReportArgs {
            terminal_id: "01a254bc-f780-7006-8006-5eed00000006".into(),
            generation: 2,
            source: AdapterReportSource::ClaudeHook,
            event: Some("Stop".into()),
            payload_bytes: 100,
            payload: payload.as_object().unwrap().clone(),
            truncated: false,
            host: None,
        },
    }
}

fn shell(command: &str, status: &str) -> Value {
    json!([{"id": "b1", "type": "shell", "status": status, "command": command}])
}

async fn read(core: &mut Local<DuplexStream>) -> Option<Value> {
    match core.receive(DISPOSITION_BYTES).await {
        Receive::Text(text) => Some(serde_json::from_str(&text).unwrap()),
        _ => None,
    }
}

async fn asked(core: &mut Local<DuplexStream>) {
    let request = read(core).await.unwrap();
    assert_eq!(request["op"], STOP_CONTEXT_OP);
    assert_eq!(request["args"]["generation"], 2);
}

async fn answer(core: &mut Local<DuplexStream>, body: Value) {
    let mut frame = json!({"t": "res", "id": 2, "ok": true, "ev": 1});
    let body = body.as_object().unwrap().clone();
    frame.as_object_mut().unwrap().extend(body);
    core.send(&frame.to_string()).await.unwrap();
}

/// The report comes on this connection, and the hook ends once the core is done with it.
async fn reported(core: &mut Local<DuplexStream>) {
    let report = read(core).await.unwrap();
    assert_eq!(report["op"], "adapter.report");
    assert_eq!(report["args"]["event"], "Stop");
    let status = read(core).await.unwrap();
    assert_eq!(status["op"], "core.status");
    let done = json!({"t": "res", "id": 1, "ok": true, "ev": 1, "result": {}});
    core.send(&done.to_string()).await.unwrap();
}

#[tokio::test]
async fn the_cores_words_go_to_the_client_and_that_stop_is_not_reported() {
    let (hook, [mut core, mut other]) = Hook::new();
    let report = stop(json!([]));
    let text = open_wait::REQUEST;
    let (output, ()) = tokio::join!(hook.output(&report), async {
        asked(&mut core).await;
        answer(&mut core, json!({"result": {"text": text}})).await;
        assert_eq!(read(&mut core).await, None);
    });
    assert_eq!(
        output,
        Some(json!({"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": text}}))
    );
    drop(hook);
    assert_eq!(read(&mut other).await, None);
}

#[tokio::test]
async fn without_words_or_from_an_older_core_the_stop_is_reported_on_the_same_connection() {
    for body in [
        json!({"result": {}}),
        json!({"ok": false, "error": {"code": "unknown_op"}}),
    ] {
        let (hook, [mut core, _other]) = Hook::new();
        let report = stop(shell("npm test", "running"));
        let (output, ()) = tokio::join!(hook.output(&report), async {
            asked(&mut core).await;
            answer(&mut core, body).await;
            reported(&mut core).await;
        });
        assert_eq!(output, None);
    }
}

#[tokio::test]
async fn a_core_that_answers_too_late_gets_the_report_and_the_turn_ends() {
    let (hook, [mut late, mut core]) = Hook::new();
    let report = stop(json!([]));
    let began = std::time::Instant::now();
    let (output, ()) = tokio::join!(hook.output(&report), async {
        asked(&mut late).await;
        // The answer never comes: the hook leaves this connection and reports on its own one.
        assert_eq!(read(&mut late).await, None);
        reported(&mut core).await;
    });
    assert_eq!(output, None);
    assert!(began.elapsed() >= STOP_BOUND);
}

#[tokio::test]
async fn a_named_wait_is_not_asked_for() {
    let named = |command, status| stop_context_args(&stop(shell(command, status)).args).is_none();
    assert!(named("ade event wait", "running"));
    // It has ended, it is another command, or it leaves the mailbox alone.
    assert!(!named("ade event wait", "completed"));
    assert!(!named("ade event wait --task ALPHA-1", "running"));
    assert!(!named("ade event wait --no-mail --ci abc123", "running"));
    assert!(!named("sleep 100", "running"));

    let (hook, [mut core, _other]) = Hook::new();
    let report = stop(shell("ade event wait", "running"));
    let (output, ()) = tokio::join!(hook.output(&report), reported(&mut core));
    assert_eq!(output, None);

    // The end of an agent that the session's own agent has started is no end of its turn.
    let mut other = stop(json!([]));
    other
        .args
        .payload
        .insert("agent_id".into(), json!("subagent"));
    assert_eq!(stop_context_args(&other.args), None);
}

/// Qwen Code reports no begin of a turn that it began itself, so its id tells the turns apart. A
/// core from before that refuses the field, and Claude Code's `Stop` never carries it.
#[tokio::test]
async fn only_a_client_that_does_not_report_each_begin_names_the_turn() {
    let mut report = stop(json!([])).args;
    let id = json!("7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a########2");
    let named = |report: &ReportArgs| json!(stop_context_args(report).unwrap());
    report.payload.insert("prompt_id".into(), id.clone());
    assert_eq!(named(&report).get("prompt_id"), None);
    report.source = AdapterReportSource::QwenHook;
    assert_eq!(named(&report)["prompt_id"], id);
    report.payload.remove("prompt_id");
    assert_eq!(named(&report).get("prompt_id"), None);
    report.source = AdapterReportSource::CodexHook;
    assert_eq!(stop_context_args(&report), None);
}

/// A `Stop` of Antigravity with nothing in the background, by its recording (adapters.md 6.5).
fn antigravity_stop() -> ReportNotification {
    let session = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
    let payload = json!({
        "hookEventName": "Stop", "conversationId": session, "rootConversationId": session,
        "terminationReason": "NO_TOOL_CALL", "error": "", "fullyIdle": true,
        "executionNum": 0, "continuationActive": false,
    });
    let mut stop = stop(json!([]));
    stop.args.source = AdapterReportSource::AntigravityHook;
    stop.args.payload = payload.as_object().unwrap().clone();
    stop
}

/// Event: a person has a check of their own at each `Stop`. After an answer of ours the client would
/// run no other `Stop` hook.
#[tokio::test]
async fn antigravitys_stop_is_reported_and_asks_for_nothing() {
    let (hook, [mut core, _other]) = Hook::new();
    let report = antigravity_stop();
    let (output, ()) = tokio::join!(hook.output(&report), reported(&mut core));
    assert_eq!(output, None);
}

/// The first call of the model in a turn, by the recording (adapters.md 6.5).
fn antigravity_begin() -> ReportNotification {
    let mut begin = antigravity_stop();
    begin.args.event = Some("PreInvocation".into());
    let payload = &mut begin.args.payload;
    payload.insert("hookEventName".into(), json!("PreInvocation"));
    payload.insert("invocationNum".into(), json!(0));
    begin
}

#[tokio::test]
async fn the_words_for_antigravity_come_after_the_report_of_the_begin_and_in_its_own_form() {
    let text = open_wait::BEGIN;
    let words = json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]});
    for (result, output) in [
        (json!({"phone": false, "text": text}), Some(words)),
        (json!({"phone": false}), None),
    ] {
        let (hook, [mut core, _other]) = Hook::new();
        let report = antigravity_begin();
        let (printed, ()) = tokio::join!(hook.output(&report), async {
            let report = read(&mut core).await.unwrap();
            assert_eq!(report["op"], "adapter.report");
            let request = read(&mut core).await.unwrap();
            assert_eq!(request["op"], PROMPT_CONTEXT_OP);
            let answer = json!({"t": "res", "id": 1, "ok": true, "ev": 1, "result": result});
            core.send(&answer.to_string()).await.unwrap();
        });
        assert_eq!(printed, output);
    }
}

/// What a hook adds stays in the conversation, so more than one text in a turn would pile up.
#[test]
fn only_the_first_call_of_a_turn_of_the_sessions_own_agent_asks_for_words() {
    let asks = |report: &ReportNotification| prompt_context_args(&report.args).is_some();
    assert!(asks(&antigravity_begin()));
    assert!(!asks(&antigravity_stop()));
    for (field, value) in [
        ("invocationNum", json!(1)),
        ("invocationNum", Value::Null),
        ("rootConversationId", json!("another")),
    ] {
        let mut later = antigravity_begin();
        later.args.payload.insert(field.into(), value.clone());
        assert!(!asks(&later), "{field}: {value}");
    }
}
