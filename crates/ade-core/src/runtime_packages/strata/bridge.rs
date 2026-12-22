//! One-shot requests to Strata Control's owner-local management protocol, version 1
//! (local-models.md "Strata serving bridge").

use std::{
    ffi::OsString,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use ade_platform::{Environment, LaunchSpec, PipedStdio, ProcessSupervisor, Signal};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use super::CONTROL_MODULE;

const SCHEMA_VERSION: u32 = 1;
const RESPONSE_LIMIT: u64 = 1024 * 1024;
const QUERY_BOUND: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(1);
/// The owner host's drain limit for requests in flight.
pub(super) const DRAIN_SECONDS: u32 = 10;
/// Longer than the host's own drain, kill and reap limits together.
const STOP_WAIT_SECONDS: u32 = 45;
const STOP_BOUND: Duration = Duration::from_secs(STOP_WAIT_SECONDS as u64 + 10);

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum BridgeError {
    /// The management process could not run or ended without an answer.
    Process,
    /// No answer within the deadline. A change it asked for may still have happened.
    Timeout,
    /// The answer is not version 1 of the protocol.
    Protocol,
    /// Strata refused the request. Its own code is kept only when it is a plain identifier,
    /// because its sentences can name local paths.
    Refused { reason: Option<String> },
}

/// The resolved Control process of one tuple with the folders of one launch.
#[derive(Clone)]
pub(super) struct Control {
    pub(super) program: PathBuf,
    pub(super) cwd: PathBuf,
    pub(super) env: Environment,
}

pub(super) struct Bridge {
    processes: Arc<dyn ProcessSupervisor>,
    control: Control,
    profile: String,
}

pub(super) struct StartPlan {
    pub(super) profile_revision: String,
    pub(super) source_sha256: String,
    pub(super) engine: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum HostState {
    Stopped,
    Starting,
    Ready,
    Failed,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
pub(super) struct HostStatus {
    pub(super) state: HostState,
    #[serde(default)]
    pub(super) instance_id: Option<String>,
    #[serde(default)]
    pub(super) api_url: Option<String>,
    #[serde(default)]
    pub(super) api_identity_verified: bool,
    #[serde(default)]
    pub(super) launch_attested: bool,
}

#[derive(Deserialize)]
struct StartReply {
    plan: StartReplyPlan,
}

#[derive(Deserialize)]
struct StartReplyPlan {
    launch: LaunchReply,
    source_sha256: String,
}

#[derive(Deserialize)]
struct LaunchReply {
    profile_revision: String,
    engine_exe: PathBuf,
}

#[derive(Deserialize)]
struct StopReply {
    plan: StopReplyPlan,
}

#[derive(Deserialize)]
struct StopReplyPlan {
    owner_id: String,
    instance_id: Option<String>,
}

impl Bridge {
    pub(super) fn new(
        processes: Arc<dyn ProcessSupervisor>,
        control: Control,
        profile: String,
    ) -> Self {
        Self {
            processes,
            control,
            profile,
        }
    }

    /// Blocking. Validate the saved profile and pin what a launch would use.
    pub(super) fn plan_start(&self) -> Result<StartPlan, BridgeError> {
        let reply: StartReply = accepted(self.request(
            "runtime.start.plan",
            &json!({ "shutdown_timeout_s": DRAIN_SECONDS }),
            QUERY_BOUND,
        )?)?;
        let StartReplyPlan {
            launch,
            source_sha256,
        } = reply.plan;
        if !lower_hex(&launch.profile_revision, 16) || !lower_hex(&source_sha256, 64) {
            return Err(BridgeError::Protocol);
        }
        Ok(StartPlan {
            profile_revision: launch.profile_revision,
            source_sha256,
            engine: launch.engine_exe,
        })
    }

    /// Blocking. A failed or lost runtime is an answer here, not a refusal.
    pub(super) fn status(&self) -> Result<HostStatus, BridgeError> {
        let reply = self.request("runtime.status", &json!({}), QUERY_BOUND)?;
        if reply.get("state").is_none() {
            return accepted(reply);
        }
        let status: HostStatus =
            serde_json::from_value(reply).map_err(|_| BridgeError::Protocol)?;
        if status
            .instance_id
            .as_ref()
            .is_some_and(|instance| !lower_hex(instance, 32))
        {
            return Err(BridgeError::Protocol);
        }
        Ok(status)
    }

    /// Blocking. Drain and stop exactly the owner and instance the plan reports.
    pub(super) fn stop(&self) -> Result<(), BridgeError> {
        let reply: StopReply =
            accepted(self.request("runtime.stop.plan", &json!({}), QUERY_BOUND)?)?;
        let params = json!({
            "wait_s": STOP_WAIT_SECONDS,
            "if_owner_id": reply.plan.owner_id,
            "if_instance_id": reply.plan.instance_id,
        });
        accepted::<Value>(self.request("runtime.stop", &params, STOP_BOUND)?).map(|_| ())
    }

    fn request(&self, action: &str, params: &Value, bound: Duration) -> Result<Value, BridgeError> {
        let request = json!({
            "schema_version": SCHEMA_VERSION,
            "action": action,
            "profile": self.profile,
            "params": params,
        });
        let spec = LaunchSpec {
            program: self.control.program.clone(),
            args: module_args(CONTROL_MODULE),
            cwd: self.control.cwd.clone(),
            env: self.control.env.clone(),
            tag: format!("strata-bridge-{}", Uuid::now_v7()),
            sandbox: None,
        };
        let mut child = self
            .processes
            .spawn_piped(
                &spec,
                PipedStdio {
                    stdin: true,
                    stdout: true,
                    stderr: false,
                },
            )
            .map_err(|_| BridgeError::Process)?;
        let (sender, receiver) = mpsc::channel();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        // The pipes block, so a worker owns them and the deadline stays with the caller.
        thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                // A process that ended early closes the pipe. Its missing answer reports that.
                let _ = stdin.write_all(request.to_string().as_bytes());
            }
            let mut answer = Vec::new();
            let read = stdout
                .map(|stdout| stdout.take(RESPONSE_LIMIT + 1).read_to_end(&mut answer))
                .is_some_and(|result| result.is_ok());
            let _ = sender.send(read.then_some(answer));
        });
        let answer = receiver.recv_timeout(bound);
        // The request owns its process tree, whether or not it answered.
        let stopped = child.tree.stop(Signal::Terminate, STOP_GRACE);
        let answer = match answer {
            Ok(Some(answer)) if stopped.is_ok() => answer,
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(BridgeError::Timeout),
            _ => return Err(BridgeError::Process),
        };
        if answer.is_empty() {
            return Err(BridgeError::Process);
        }
        if answer.len() as u64 > RESPONSE_LIMIT {
            return Err(BridgeError::Protocol);
        }
        let reply: Value = serde_json::from_slice(&answer).map_err(|_| BridgeError::Protocol)?;
        if reply["schema_version"] != json!(SCHEMA_VERSION) || !reply["ok"].is_boolean() {
            return Err(BridgeError::Protocol);
        }
        Ok(reply)
    }
}

/// Isolated interpreter flags: no bytecode files, no `PYTHON*` variables, no user packages.
pub(super) fn module_args(module: &str) -> Vec<OsString> {
    ["-BEs", "-m", module].map(OsString::from).into()
}

fn accepted<T: DeserializeOwned>(reply: Value) -> Result<T, BridgeError> {
    if reply["ok"] != json!(true) {
        let reason = reply["error"]
            .as_str()
            .filter(|reason| {
                (1..=64).contains(&reason.len())
                    && reason
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            })
            .map(str::to_owned);
        return Err(BridgeError::Refused { reason });
    }
    serde_json::from_value(reply).map_err(|_| BridgeError::Protocol)
}

fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
