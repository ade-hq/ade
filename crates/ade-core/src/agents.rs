//! The agent CLI forwarder and the core's local report intake.

use std::{
    collections::HashSet,
    ffi::OsString,
    io::{self, Read, stdin},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub(crate) mod antigravity;
mod checkout;
pub mod claude;
pub(crate) mod client_prompts;
pub(crate) mod codex;
pub(crate) mod codex_binding;
pub(crate) mod continuation;
pub(crate) mod folder_trust;
pub mod introduction;
pub(crate) mod introductions;
pub(crate) mod managed;
pub mod mcp;
pub mod memory;
pub(crate) mod open_wait;
pub(crate) mod opencode;
pub(crate) mod overload;
pub(crate) mod own_program;
pub(crate) mod qwen;
pub(crate) mod refused;
pub(crate) mod role_profile;
pub(crate) mod standing;
pub(crate) mod turn_end;
pub(crate) mod waits;

use ade_platform::{PlatformConfig, Stage, hook_shell_command};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{
    ipc::{Carrier, HELLO_BYTES, Local, Receive},
    supervisor::Service,
    wire::{
        JsonObject,
        agents::{
            AdapterReportSource, FEATURE, MAX_REPORT_BYTES, PROMPT_CONTEXT_OP, PromptContextArgs,
            PromptContextResult, ReportArgs, ReportNotification, ReportOp, STOP_CONTEXT_OP,
            StopContextResult,
        },
        control::{self, CompactionContextArgs, CompactionContextResult, CompactionEvent},
        envelope::NotificationTag,
        session::Welcome,
    },
};

/// The message a turn starts with, in the client's own field.
pub(crate) fn prompt_text(report: &ReportArgs) -> Option<&str> {
    ["submitted_prompt", "prompt", "lastUserInput"]
        .into_iter()
        .find_map(|field| report.payload.get(field))
        .and_then(Value::as_str)
}

/// Whether Claude Code began this turn itself: a background command of the agent ended, and the
/// client wakes the agent with a notice where a person's words would be. A prompt that holds
/// anything beside notices is a person's.
pub(crate) fn client_began(report: &ReportArgs) -> bool {
    report.source == AdapterReportSource::ClaudeHook
        && report.event.as_deref() == Some("UserPromptSubmit")
        && prompt_text(report).is_some_and(|prompt| only_notices(prompt).is_some())
}

/// The inside of each `<task-notification>` block of a text that holds nothing else, in order.
/// A text with anything beside such blocks gives none.
pub(crate) fn only_notices(prompt: &str) -> Option<Vec<&str>> {
    let mut rest = prompt.trim();
    let mut blocks = Vec::new();
    while let Some((block, after)) = rest
        .strip_prefix("<task-notification>")
        .and_then(|block| block.split_once("</task-notification>"))
    {
        blocks.push(block);
        rest = after.trim_start();
        if rest.is_empty() {
            return Some(blocks);
        }
    }
    None
}

const FORWARD_BOUND: Duration = Duration::from_secs(2);
/// For the core's words at a `Stop`. After it the turn ends as it would without ADE, and the
/// report still has its own time.
const STOP_BOUND: Duration = Duration::from_secs(1);
#[cfg(feature = "test-loopback")]
pub(crate) const TEST_HOOK_ROOT: &str = "ADE_TEST_HOOK_ROOT";
#[cfg(feature = "test-loopback")]
pub(crate) const TEST_HOOK_INSTANCE: &str = "ADE_TEST_HOOK_INSTANCE";

#[cfg(feature = "test-loopback")]
pub(crate) fn set_test_hook_endpoint(service: &Service, env: &mut ade_platform::Environment) {
    if let Some((root, suffix)) = service.hook_test_instance.get() {
        env.set(TEST_HOOK_ROOT, root);
        env.set(TEST_HOOK_INSTANCE, suffix);
    }
}

pub fn hook_main(mut args: impl Iterator<Item = OsString>) {
    let Some(source) = args.next().and_then(|source| {
        serde_json::from_value::<AdapterReportSource>(Value::String(source.into_string().ok()?))
            .ok()
    }) else {
        return;
    };
    let mut extra = args.collect::<Vec<_>>();
    if source == AdapterReportSource::ClaudeHook
        && let [event, mode] = extra.as_slice()
        && mode == "compact"
    {
        if let Some(event) = event.to_str() {
            compaction_hook(event);
        }
        return;
    }
    // Claude Code's status line has a source of its own; Antigravity's is the event
    // `statusline` of its hook source (adapters.md 3, 4.5).
    let statusline = if source == AdapterReportSource::ClaudeStatusline {
        Some(None)
    } else if source == AdapterReportSource::AntigravityHook
        && extra.len() == 1
        && extra[0] == "statusline"
    {
        Some(Some("statusline".to_owned()))
    } else {
        None
    };
    if let Some(event) = statusline {
        let mut remaining = stdin().lock();
        let mut bytes = Vec::new();
        if (&mut remaining)
            .take((MAX_REPORT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .is_ok()
        {
            if let Some((terminal_id, generation)) = hook_generation() {
                send_report(terminal_id, generation, source, event, &bytes);
            }
            if let Some(command) = std::env::var_os("ADE_CHAIN_STATUSLINE") {
                chain_statusline(command, bytes.as_slice().chain(remaining));
            }
        }
        return;
    }
    if source == AdapterReportSource::CodexNotify {
        let Some(payload) = extra.pop() else { return };
        if let Some((program, args)) = extra.split_first() {
            let _ = Command::new(program)
                .args(args)
                .arg(&payload)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
        if let Some((terminal_id, generation)) = hook_generation()
            && let Some(text) = payload.to_str()
        {
            let bytes = text.as_bytes();
            send_report(
                terminal_id,
                generation,
                source,
                None,
                &bytes[..bytes.len().min(MAX_REPORT_BYTES + 1)],
            );
        }
    } else {
        let Some((terminal_id, generation)) = hook_generation() else {
            return;
        };
        let event = match extra.as_slice() {
            [] => None,
            [event] => {
                let Some(event) = event.to_str() else { return };
                Some(event.to_owned())
            }
            _ => return,
        };
        let mut bytes = Vec::new();
        if stdin()
            .take((MAX_REPORT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .is_ok()
        {
            send_report(terminal_id, generation, source, event, &bytes);
        }
    }
}

fn hook_generation() -> Option<(String, u64)> {
    let (Ok(terminal_id), Ok(generation)) = (
        std::env::var("ADE_TERMINAL_ID"),
        std::env::var("ADE_GENERATION"),
    ) else {
        return None;
    };
    let generation = generation.parse::<u64>().ok()?;
    if generation == 0
        || !uuid::Uuid::parse_str(&terminal_id).is_ok_and(|id| id.get_version_num() == 7)
    {
        return None;
    }
    Some((terminal_id, generation))
}

fn send_report(
    terminal_id: String,
    generation: u64,
    source: AdapterReportSource,
    event: Option<String>,
    bytes: &[u8],
) {
    let truncated = bytes.len() > MAX_REPORT_BYTES;
    let payload = if truncated {
        JsonObject::new()
    } else {
        let Ok(payload) = serde_json::from_slice::<JsonObject>(bytes) else {
            return;
        };
        payload
    };
    let report = ReportNotification {
        t: NotificationTag::Ntf,
        op: ReportOp::Report,
        args: ReportArgs {
            terminal_id,
            generation,
            source,
            event,
            payload,
            truncated,
            payload_bytes: bytes.len() as u64,
            // The Codex process that ran the hook: the forwarder's parent after the `exec` in
            // ADE's command, and one shell further up on Windows (homes.md 3.3).
            host: (source == AdapterReportSource::CodexHook)
                .then(crate::homes::codex_process::hook_host)
                .flatten()
                .map(|stamp| crate::wire::agents::ReportHost {
                    pid: stamp.pid,
                    start: stamp.start,
                }),
        },
    };
    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        && let Some(output) = runtime.block_on(hook_output(&report, || hook_connection(FEATURE)))
    {
        use std::io::Write;
        let _ = writeln!(io::stdout().lock(), "{output}");
    }
}

fn chain_statusline(command: OsString, mut payload: impl Read) {
    if let Ok(mut child) = hook_shell_command(command)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = io::copy(&mut payload, &mut stdin);
        }
        let _ = child.wait();
    }
}

/// Hands the report to the core and gives what the hook prints for the client.
async fn hook_output<S: AsyncRead + AsyncWrite + Send + Unpin>(
    report: &ReportNotification,
    connect: impl AsyncFn() -> Option<Local<S>>,
) -> Option<Value> {
    let mut wire = None;
    if let Some(args) = stop_context_args(&report.args) {
        let asked = tokio::time::timeout(STOP_BOUND, async {
            let mut wire = connect().await?;
            let text = stop_context(&mut wire, args).await?;
            Some((wire, text))
        });
        match asked.await.ok().flatten() {
            // The agent goes on in the same turn, so this `Stop` is no end to report.
            Some((_, Some(text))) => return Some(stop_hook_output(&text)),
            Some((open, None)) => wire = Some(open),
            None => {}
        }
    }
    let prompt = tokio::time::timeout(FORWARD_BOUND, async {
        let wire = match wire {
            Some(wire) => wire,
            None => connect().await?,
        };
        forward(wire, report).await
    });
    prompt_hook_output(prompt.await.ok().flatten()?)
}

pub(crate) fn prompt_context_args(report: &ReportArgs) -> Option<PromptContextArgs> {
    match report.source {
        AdapterReportSource::ClaudeHook | AdapterReportSource::CodexHook => {
            root_hook_args(report, "UserPromptSubmit")
        }
        AdapterReportSource::AntigravityHook => antigravity_begin_args(report),
        _ => None,
    }
}

/// The first call of the model in a turn of the session's own agent (docs/contracts/adapters.md
/// 6.5). What a hook adds stays in the conversation, so the later calls of the turn add nothing.
fn antigravity_begin_args(report: &ReportArgs) -> Option<PromptContextArgs> {
    let said = |name: &str| report.payload.get(name);
    let session_id = said("conversationId")?.as_str()?;
    if report.truncated
        || report.event.as_deref() != Some("PreInvocation")
        || said("invocationNum")?.as_u64()? != 0
        || said("rootConversationId")?.as_str()? != session_id
    {
        return None;
    }
    uuid::Uuid::parse_str(session_id).ok()?;
    Some(PromptContextArgs {
        terminal_id: report.terminal_id.clone(),
        generation: report.generation,
        session_id: session_id.into(),
        prompt_id: None,
    })
}

/// A `Stop` that names the agent's open wait has nothing to ask the core for (tasks.md 3.3).
/// Antigravity's never asks: after an answer the client runs no other `Stop` hook.
pub(crate) fn stop_context_args(report: &ReportArgs) -> Option<PromptContextArgs> {
    let wakes = open_wait::wakes(report.source.client())?;
    if open_wait::named(&report.payload) {
        return None;
    }
    let mut args = root_hook_args(report, "Stop")?;
    // An older core refuses the field, so it goes only where the core needs it.
    if !wakes.reports_begin {
        let id = report.payload.get("prompt_id").and_then(Value::as_str);
        args.prompt_id = id.filter(|id| !id.is_empty()).map(str::to_owned);
    }
    Some(args)
}

/// Only the session's own agent, not one that it started.
fn root_hook_args(report: &ReportArgs, event: &str) -> Option<PromptContextArgs> {
    if report.truncated
        || report.event.as_deref() != Some(event)
        || report.payload.get("hook_event_name")?.as_str()? != event
        || report
            .payload
            .get("agent_id")
            .is_some_and(|id| !id.is_null())
    {
        return None;
    }
    let session_id = report.payload.get("session_id")?.as_str()?;
    uuid::Uuid::parse_str(session_id).ok()?;
    Some(PromptContextArgs {
        terminal_id: report.terminal_id.clone(),
        generation: report.generation,
        session_id: session_id.into(),
        prompt_id: None,
    })
}

/// What the core has for the agent beside the person's words. The changed step stands first. Only
/// Antigravity CLI gets a `text`, and it gets nothing else.
fn prompt_hook_output(prompt: PromptContextResult) -> Option<Value> {
    match (prompt.step, prompt.phone) {
        (Some(step), true) => Some(prompt_output(&format!("{step}\n\n{}", phone_context()))),
        (Some(step), false) => Some(prompt_output(&step)),
        (None, true) => Some(phone_hook_output()),
        (None, false) => prompt.text.as_deref().map(begin_hook_output),
    }
}

fn phone_hook_output() -> Value {
    prompt_output(&phone_context())
}

fn phone_context() -> String {
    let guidance = crate::tasks::mail::PHONE_GUIDANCE;
    format!(
        "Recent owner mail came from a phone. For this reply, the owner may be on a phone. {guidance}"
    )
}

fn prompt_output(context: &str) -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": context}})
}

/// Antigravity's form of a text for the agent before the call of the model.
fn begin_hook_output(text: &str) -> Value {
    json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]})
}

fn stop_hook_output(text: &str) -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": text}})
}

/// What the core says to a `Stop`, `Some(None)` when it has no words. A core that knows no such
/// request has none.
async fn stop_context<S: AsyncRead + AsyncWrite + Send + Unpin>(
    wire: &mut Local<S>,
    args: PromptContextArgs,
) -> Option<Option<String>> {
    let mut answer = hook_reply(
        wire,
        json!({"t": "req", "id": 2, "op": STOP_CONTEXT_OP, "args": args}),
    )
    .await?;
    let result = serde_json::from_value::<StopContextResult>(answer["result"].take());
    Some(result.ok().and_then(|result| result.text))
}

async fn forward<S: AsyncRead + AsyncWrite + Send + Unpin>(
    mut wire: Local<S>,
    report: &ReportNotification,
) -> Option<PromptContextResult> {
    let prompt = prompt_context_args(&report.args);
    // Claude's prompt report supplies lifecycle evidence. Codex's prompt hook
    // only asks for context and does not produce an adapter state report.
    if prompt.is_none() || report.args.source != AdapterReportSource::CodexHook {
        wire.send(&serde_json::to_string(report).ok()?).await.ok()?;
    }
    if let Some(args) = prompt {
        let mut answer = hook_reply(
            &mut wire,
            json!({"t": "req", "id": 1, "op": PROMPT_CONTEXT_OP, "args": args}),
        )
        .await?;
        if answer["ok"] != true {
            return None;
        }
        return serde_json::from_value(answer["result"].take()).ok();
    }
    // The core handles a notification before it reads the connection's next frame, so the answer
    // to this request is the report's disposition: the forwarder, whose parent admits a Codex
    // report (homes.md 3.3), lives until the core is done with it.
    hook_reply(
        &mut wire,
        json!({"t": "req", "id": 1, "op": "core.status", "args": {}}),
    )
    .await?;
    None
}

#[cfg(test)]
#[path = "agents/stop_context_tests.rs"]
mod stop_context_tests;

#[cfg(test)]
mod prompt_context_tests {
    use super::*;

    #[test]
    fn only_root_prompt_hooks_request_phone_context() {
        let session = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
        for source in [
            AdapterReportSource::ClaudeHook,
            AdapterReportSource::CodexHook,
        ] {
            let mut report = ReportArgs {
                terminal_id: "01a254bc-f780-7006-8006-5eed00000006".into(),
                generation: 2,
                source,
                event: Some("UserPromptSubmit".into()),
                payload: json!({"hook_event_name": "UserPromptSubmit", "session_id": session})
                    .as_object()
                    .unwrap()
                    .clone(),
                payload_bytes: 100,
                truncated: false,
                host: None,
            };
            let args = prompt_context_args(&report).unwrap();
            assert_eq!(args.terminal_id, report.terminal_id);
            assert_eq!(args.generation, 2);
            assert_eq!(args.session_id, session);
            report.payload.insert("agent_id".into(), json!("subagent"));
            assert!(prompt_context_args(&report).is_none());
            report.payload.remove("agent_id");
            report.event = Some("SessionStart".into());
            assert!(prompt_context_args(&report).is_none());
            report.event = Some("UserPromptSubmit".into());
            report.truncated = true;
            assert!(prompt_context_args(&report).is_none());
        }
    }

    #[test]
    fn phone_context_is_a_prompt_hook_output_without_a_decision() {
        let output = phone_hook_output();
        assert_eq!(output.as_object().unwrap().len(), 1);
        let hook = &output["hookSpecificOutput"];
        assert_eq!(hook["hookEventName"], "UserPromptSubmit");
        assert!(
            hook["additionalContext"]
                .as_str()
                .unwrap()
                .contains("may be on a phone")
        );
    }

    /// Event: the person pressed Draft at the computer or on a phone, and sends the next prompt.
    #[test]
    fn a_changed_step_stands_before_the_guidance_for_the_phone() {
        let added = |phone, step: Option<&str>| {
            let step = step.map(Into::into);
            prompt_hook_output(PromptContextResult {
                phone,
                step,
                text: None,
            })
        };
        assert_eq!(added(false, None), None);
        assert_eq!(added(true, None), Some(phone_hook_output()));
        let alone = added(false, Some("The step changed.")).unwrap();
        let expected = json!({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit",
            "additionalContext": "The step changed."}});
        assert_eq!(alone, expected);
        let both = added(true, Some("The step changed.")).unwrap();
        let both = both["hookSpecificOutput"]["additionalContext"].as_str();
        assert!(
            both.unwrap()
                .starts_with("The step changed.\n\nRecent owner mail came from a phone.")
        );
    }
}

/// The core gives the notice of a changed step only to a hook that knows the steps.
pub(crate) const HOOK_FEATURES: &[&str] = &[
    FEATURE,
    crate::wire::tasks::FEATURE,
    crate::wire::strictness::FEATURE,
];

async fn hook_connection(feature: &str) -> Option<Local> {
    let config = PlatformConfig::default();
    #[cfg(feature = "test-loopback")]
    let config = PlatformConfig {
        root_override: std::env::var_os(TEST_HOOK_ROOT).map(Into::into),
        instance_suffix: std::env::var(TEST_HOOK_INSTANCE).ok(),
        ..config
    };
    let platform = ade_platform::native(config).ok()?;
    let connection = platform.ipc.connect(FORWARD_BOUND).await.ok()?;
    let mut wire = Local::new(connection.stream);
    let features = if feature == control::FEATURE {
        &[FEATURE, crate::wire::accounts::FEATURE, control::FEATURE][..]
    } else {
        HOOK_FEATURES
    };
    wire.send(
        &json!({
            "t": "hello",
            "protocol": {"versions": [1]},
            "client": {"name": "ade-hook", "version": env!("CARGO_PKG_VERSION")},
            "features": features,
            "auth": {"scheme": "peer"},
        })
        .to_string(),
    )
    .await
    .ok()?;
    let Receive::Text(welcome) = wire.receive(HELLO_BYTES).await else {
        return None;
    };
    let welcome: Welcome = serde_json::from_str(&welcome).ok()?;
    welcome
        .features
        .iter()
        .any(|name| name == feature)
        .then_some(wire)
}

async fn hook_reply<S: AsyncRead + AsyncWrite + Send + Unpin>(
    wire: &mut Local<S>,
    request: Value,
) -> Option<Value> {
    wire.send(&request.to_string()).await.ok()?;
    let id = &request["id"];
    loop {
        let Receive::Text(text) = wire.receive(DISPOSITION_BYTES).await else {
            return None;
        };
        let answer: serde_json::Value = serde_json::from_str(&text).ok()?;
        if answer["t"] == "res" && answer["id"] == *id {
            return Some(answer);
        }
    }
}

fn compaction_hook(event: &str) {
    let Some((terminal_id, generation)) = hook_generation() else {
        return;
    };
    let mut bytes = Vec::new();
    if stdin()
        .take((MAX_REPORT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_REPORT_BYTES
    {
        return;
    }
    let Ok(payload) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let Some(session_id) = payload["session_id"]
        .as_str()
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
    else {
        return;
    };
    if payload["hook_event_name"] != event {
        return;
    }
    let (event, trigger, source) = match event {
        "PreCompact" => {
            let Ok(trigger) = serde_json::from_value(payload["trigger"].clone()) else {
                return;
            };
            (CompactionEvent::PreCompact, Some(trigger), None)
        }
        "SessionStart" => {
            let Ok(source) = serde_json::from_value(payload["source"].clone()) else {
                return;
            };
            (CompactionEvent::SessionStart, None, Some(source))
        }
        _ => return,
    };
    let args = CompactionContextArgs {
        terminal_id,
        generation,
        session_id: session_id.into(),
        event,
        trigger,
        source,
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let text = runtime.block_on(async {
        tokio::time::timeout(FORWARD_BOUND, async {
            let mut wire = hook_connection(control::FEATURE).await?;
            let mut answer = hook_reply(
                &mut wire,
                json!({
                    "t": "req", "id": 1, "op": control::COMPACTION_OP, "args": args,
                }),
            )
            .await?;
            if answer["ok"] != true {
                return None;
            }
            serde_json::from_value::<CompactionContextResult>(answer["result"].take())
                .ok()?
                .text
        })
        .await
        .ok()
        .flatten()
    });
    if let Some(text) = text {
        let output = match event {
            CompactionEvent::PreCompact => text,
            CompactionEvent::SessionStart => json!({
                "hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}
            })
            .to_string(),
        };
        use std::io::Write;
        let _ = writeln!(io::stdout().lock(), "{output}");
    }
}

/// The largest frame the forwarder reads while it waits for the disposition.
const DISPOSITION_BYTES: u64 = 1 << 20;

#[derive(Clone, Copy)]
pub(crate) enum ReportOutcome {
    Accepted,
    FeatureAbsent,
    Malformed,
    Oversized,
    UnknownTerminal,
    ForeignGeneration,
    Ended,
    HookNotInstalled,
    WrongClient,
    UnverifiedSession,
    StoreUnavailable,
}

impl ReportOutcome {
    fn marker(self) -> &'static str {
        match self {
            Self::Accepted => "adapter.report.accepted",
            Self::FeatureAbsent => "adapter.report.refused.feature_absent",
            Self::Malformed => "adapter.report.refused.malformed",
            Self::Oversized => "adapter.report.refused.oversized",
            Self::UnknownTerminal => "adapter.report.refused.unknown_terminal",
            Self::ForeignGeneration => "adapter.report.refused.foreign_generation",
            Self::Ended => "adapter.report.refused.ended",
            Self::HookNotInstalled => "adapter.report.refused.hook_not_installed",
            Self::WrongClient => "adapter.report.refused.wrong_client",
            Self::UnverifiedSession => "adapter.report.refused.unverified_session",
            Self::StoreUnavailable => "adapter.report.refused.store_unavailable",
        }
    }
}

#[derive(Default)]
pub(crate) struct ReportDiagnostics {
    counts: [AtomicU64; ReportOutcome::StoreUnavailable as usize + 1],
    /// The terminal ids of the test reports `own_program` waits for.
    awaited: Mutex<HashSet<String>>,
    /// The file at the core's path whose test report arrived last.
    serving: Mutex<Option<ade_platform::FileIdentity>>,
}

impl ReportDiagnostics {
    pub(crate) fn record(&self, outcome: ReportOutcome) {
        self.counts[outcome as usize].fetch_add(1, Ordering::Relaxed);
    }

    fn await_test(&self, id: &str) {
        let mut awaited = self.awaited.lock().expect("test reports poisoned");
        awaited.insert(id.to_owned());
    }

    /// Ends the wait for `id`. False when nothing waited for it, or no longer.
    fn end_test(&self, id: &str) -> bool {
        self.awaited
            .lock()
            .expect("test reports poisoned")
            .remove(id)
    }
}

impl Service {
    pub(crate) fn adapter_report(
        self: &Arc<Self>,
        message: Value,
        agents: bool,
        peer: Option<crate::homes::codex_process::ProcessStamp>,
        generation: Option<&(String, u64)>,
    ) {
        if !agents {
            self.record_adapter_report(None, ReportOutcome::FeatureAbsent);
            return;
        }
        let Some(report) = self.decoder.requests.decode_report(message) else {
            self.record_adapter_report(None, ReportOutcome::Malformed);
            return;
        };
        let args = report.args;
        if self.adapter_reports.end_test(&args.terminal_id) {
            return;
        }
        if generation.is_some_and(|(terminal, generation)| {
            *terminal != args.terminal_id || *generation != args.generation
        }) {
            self.record_adapter_report(None, ReportOutcome::ForeignGeneration);
            return;
        }
        let outcome = match validate_size(&args) {
            Some(outcome) => outcome,
            None => self.pty.adapter_report(self, &args, peer),
        };
        #[cfg(test)]
        crate::pty::tests_hook::passes("before the accepted report trace", &args.terminal_id);
        self.record_adapter_report(Some(&args.terminal_id), outcome);
    }

    pub(crate) fn record_adapter_report(&self, terminal: Option<&str>, outcome: ReportOutcome) {
        self.adapter_reports.record(outcome);
        self.platform.trace.emit(
            terminal.unwrap_or("ade-core"),
            None,
            Stage::Core(outcome.marker()),
        );
    }
}

fn validate_size(args: &ReportArgs) -> Option<ReportOutcome> {
    let limit = MAX_REPORT_BYTES as u64;
    if args.truncated {
        if args.payload_bytes != limit + 1 || !args.payload.is_empty() {
            return Some(ReportOutcome::Malformed);
        }
    } else if args.payload_bytes > limit
        || serde_json::to_vec(&args.payload).is_ok_and(|payload| payload.len() > MAX_REPORT_BYTES)
    {
        return Some(ReportOutcome::Oversized);
    } else if args.payload_bytes < 2 {
        return Some(ReportOutcome::Malformed);
    }
    None
}
