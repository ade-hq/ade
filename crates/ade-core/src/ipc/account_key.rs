//! The client helper's one exchange on the local endpoint.
//!
//! This never goes through the request dispatcher, receipt journal, or connection hub.

use std::{ffi::OsString, io::Write, process::ExitCode, sync::Arc, time::Duration};

use ade_platform::{PlatformConfig, SecretValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{io::AsyncReadExt, time::timeout};
use uuid::Uuid;

use super::{Authentication, Carrier, Local};
use crate::supervisor::Service;

pub(super) const REQUEST: &str = "account_key_helper";
const BOUND: Duration = Duration::from_secs(5);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Request {
    t: String,
    terminal_id: Uuid,
    generation: u64,
}

pub(super) async fn serve(
    service: Arc<Service>,
    carrier: &mut impl Carrier,
    auth: Authentication,
    frame: Value,
) {
    let Authentication::LocalPeer { pid: Some(pid), .. } = auth else {
        return;
    };
    let Ok(request) = serde_json::from_value::<Request>(frame) else {
        return;
    };
    let peer = ade_platform::process_facts(pid).map(|facts| (pid, facts.start));
    let Some((pid, started)) = peer else {
        return;
    };
    let task = tokio::task::spawn_blocking(move || {
        service.pty.account_key_for_peer(
            &service,
            &request.terminal_id.to_string(),
            request.generation,
            pid,
            started,
        )
    });
    if let Ok(Ok(Some(key))) = timeout(BOUND, task).await {
        let _ = timeout(BOUND, carrier.send_binary(key.expose())).await;
    }
}

pub(crate) fn helper(args: &[OsString]) -> ExitCode {
    if !args.is_empty() {
        return ExitCode::FAILURE;
    }
    let read = || {
        let terminal_id = std::env::var("ADE_TERMINAL_ID").ok()?.parse().ok()?;
        let generation = std::env::var("ADE_GENERATION").ok()?.parse().ok()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        runtime.block_on(read_key(Request {
            t: REQUEST.into(),
            terminal_id,
            generation,
        }))
    };
    let Some(key) = read() else {
        eprintln!("ade: no API key is available to this launch");
        return ExitCode::FAILURE;
    };
    let mut out = std::io::stdout().lock();
    if out
        .write_all(key.expose())
        .and_then(|()| out.flush())
        .is_ok()
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn read_key(request: Request) -> Option<SecretValue> {
    let config = PlatformConfig::default();
    #[cfg(feature = "test-loopback")]
    let config = PlatformConfig {
        root_override: std::env::var_os(crate::agents::TEST_HOOK_ROOT).map(Into::into),
        instance_suffix: std::env::var(crate::agents::TEST_HOOK_INSTANCE).ok(),
        ..config
    };
    let platform = ade_platform::native(config).ok()?;
    let connection = platform.ipc.connect(BOUND).await.ok()?;
    let mut local = Local::new(connection.stream);
    timeout(BOUND, async {
        local
            .send(&serde_json::to_string(&request).ok()?)
            .await
            .ok()?;
        let stream = local.get_mut();
        let size = stream.read_u32().await.ok()?.checked_sub(1)? as usize;
        if !(1..=SecretValue::MAX_LEN).contains(&size) || stream.read_u8().await.ok()? != 1 {
            return None;
        }
        let mut key = SecretValue::new(vec![0; size]).ok()?;
        stream.read_exact(key.expose_mut()).await.ok()?;
        Some(key)
    })
    .await
    .ok()
    .flatten()
}
