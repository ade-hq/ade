//! The warning `silent` for each client (tasks.md 2.4). The tabs here run no client; those with a
//! real one are in `stop_reasons/warnings.rs`.

use super::*;
use crate::{
    tasks::warnings::SILENT,
    wire::agents::{AccountClient, AdapterReportSource, AdapterVerification, ReportArgs},
};

/// What each client gives as its sign of life. OpenCode's comes from its server's events.
const CLIENTS: [(AccountClient, Option<(AdapterReportSource, &str)>); 5] = [
    (
        AccountClient::ClaudeCode,
        Some((AdapterReportSource::ClaudeHook, "PostToolUse")),
    ),
    (
        AccountClient::Codex,
        Some((AdapterReportSource::CodexHook, "PostToolUse")),
    ),
    (
        AccountClient::QwenCode,
        Some((AdapterReportSource::QwenHook, "PostToolUse")),
    ),
    (
        AccountClient::Antigravity,
        Some((AdapterReportSource::AntigravityHook, "PostToolUse")),
    ),
    (AccountClient::OpenCode2, None),
];

/// A test hangs on a lock, and the clock on the client's screen runs until the morning.
#[test]
fn every_client_is_silent_after_its_own_last_sign_whatever_its_screen_draws() {
    run(async {
        for (client, report) in CLIENTS {
            let core = Core::start();
            core.owner(&FEATURES).await.ready().await;
            let mut case = WorkerRelaunch::with_open_wait(&core);
            let sign = case.started + 5_000;
            let warnings = &core.service.warnings;
            match report {
                Some((source, event)) => warnings.report(
                    &ReportArgs {
                        terminal_id: case.terminal.clone(),
                        generation: case.adapter.generation,
                        source,
                        event: Some(event.into()),
                        payload: Default::default(),
                        truncated: false,
                        payload_bytes: 2,
                        host: None,
                    },
                    sign,
                ),
                None => warnings.alive(&case.terminal, case.adapter.generation, sign),
            }
            case.adapter.binding.client = client;
            case.adapter.binding.session.client = client;
            case.adapter.binding.session.verification = AdapterVerification::Verified;
            let due = sign + SILENT;
            assert!(case.observe(&core, due, due - 1).is_none(), "{client:?}");
            assert_eq!(case.warned(&core), None, "{client:?}");
            assert!(case.observe(&core, due, due).is_none(), "{client:?}");
            let warning = case.warned(&core).expect("a silent worker");
            assert_eq!(
                warning.since,
                crate::supervisor::timestamp(sign),
                "{client:?}"
            );
            case.assert_one_warning(&core);

            // Without a verified session the terminal is the only sign there is.
            case.adapter.binding.session.verification = AdapterVerification::Pending;
            case.observe(&core, due, due + SILENT - 1);
            assert_eq!(case.warned(&core), None, "{client:?}");
        }
    });
}
