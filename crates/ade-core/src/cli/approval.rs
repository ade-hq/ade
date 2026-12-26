//! Approval retries keep the same arguments and operation id.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use super::{Client, Failure};
use crate::wire::strictness;

pub(super) async fn call(
    client: &mut Client<'_>,
    op: &str,
    args: Value,
    op_id: Option<Uuid>,
    bound: Option<Duration>,
) -> Result<Value, Failure> {
    if let Some(id) = op_id {
        eprintln!("op_id: {id}");
        crate::projects::create::fault::point("cli_before_write");
    }
    let deadline = Instant::now() + client.approval_timeout;
    let mut approval_id: Option<String> = None;
    let mut announced = false;
    let mut terms_retry = false;
    loop {
        let mut failure = match client
            .request(op, args.clone(), op_id, approval_id.as_deref(), bound)
            .await
        {
            Ok(result) => return Ok(result),
            Err(failure) => failure,
        };
        match failure.error.code.as_str() {
            "approval_required" => {
                let Some(id) = failure
                    .error
                    .details
                    .get("approval_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                else {
                    return Err(failure);
                };
                if !announced {
                    eprintln!(
                        "ade: waiting for the owner to approve {op}. If this command ends first, tell the owner that the request waits in adehq, and after the approval run exactly the same command again; a changed text or brief is a new request."
                    );
                    announced = true;
                }
                approval_id = match wait(client, op, &id, deadline, failure).await {
                    Ok(next) => next,
                    Err(refused) => {
                        if refused.error.details.get("reason") == Some(&json!("denied")) {
                            // The command comes back for its answer, so its role gets no letter
                            // (control.md 5.2). `strictness.set` takes no approval.
                            let proof = (op != strictness::SET_OP).then_some(id.as_str());
                            let _ = client.request(op, args.clone(), op_id, proof, bound).await;
                        }
                        return Err(refused);
                    }
                };
            }
            "approval_invalid"
                if failure.error.details.get("reason") == Some(&json!("terms_changed"))
                    && !failure.error.admitted
                    && !terms_retry =>
            {
                let changed = failure
                    .error
                    .details
                    .get("changed")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>();
                eprintln!("ade: approval terms changed ({})", changed.join(", "));
                approval_id = None;
                terms_retry = true;
            }
            _ => {
                failure.awaited_approval = announced;
                return Err(failure);
            }
        }
    }
}

async fn wait(
    client: &mut Client<'_>,
    op: &str,
    id: &str,
    deadline: Instant,
    pending: Failure,
) -> Result<Option<String>, Failure> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait_ms = remaining.as_millis().min(60_000) as u32;
        let bound = Duration::from_millis(u64::from(wait_ms)) + Duration::from_secs(2);
        let mut input = json!({"approval_id":id,"wait_ms":wait_ms});
        if let Some(command) = &client.command {
            input["command"] = json!(command);
        }
        let result = client
            .request("control.approval.wait", input, None, None, Some(bound))
            .await;
        match result {
            Ok(result) => match result["approval"]["state"].as_str() {
                Some("approved") => return Ok(Some(id.into())),
                // The press set the step already, and the same request reads it.
                Some("used") if op == strictness::SET_OP => return Ok(None),
                Some("pending") if Instant::now() >= deadline => return Err(pending),
                Some("pending") => {}
                Some(state @ ("denied" | "expired")) => {
                    let mut failure = Failure::new(
                        6,
                        "approval_invalid",
                        format!("The approval is {state}"),
                        "Run the command again if the owner asks you to.",
                    );
                    failure.error.details = json!({"approval_id":id,"reason":state})
                        .as_object()
                        .expect("details")
                        .clone();
                    return Err(failure);
                }
                _ => return Err(Failure::unknown(None)),
            },
            Err(failure) if failure.error.code == "not_found" => return Ok(None),
            Err(failure)
                if matches!(
                    failure.error.code.as_str(),
                    "unknown" | "shutting_down" | "not_ready"
                ) =>
            {
                loop {
                    match timeout_at(deadline, client.reconnect()).await {
                        Ok(Ok(true)) => break,
                        Ok(Err(failure)) if failure.exit != 7 => return Err(failure),
                        Ok(Ok(false) | Err(_)) if Instant::now() < deadline => {
                            tokio::time::sleep_until(
                                (Instant::now() + Duration::from_millis(250)).min(deadline),
                            )
                            .await;
                        }
                        _ => return Err(pending),
                    }
                }
            }
            Err(failure) => return Err(failure),
        }
    }
}
