use std::collections::HashMap;

use boon::{Compiler, ErrorKind, SchemaIndex, Schemas, SchemeUrlLoader, ValidationError};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::{
    JsonObject, account_keys,
    agents::ReportNotification,
    common::{Error, ErrorCode, Seq},
    envelope::Failure,
    requests::{REQUEST_SCHEMAS, Request},
    terminals::AckNotification,
};

const SCHEMA_ROOT: &str = "https://ade.invalid/core-ipc/v1/";
const SCHEMAS: &[&str] = &[
    include_str!("../../../../contracts/core-ipc/accounts.schema.json"),
    include_str!("../../../../contracts/core-ipc/agents.schema.json"),
    include_str!("../../../../contracts/core-ipc/common.schema.json"),
    include_str!("../../../../contracts/core-ipc/control.schema.json"),
    include_str!("../../../../contracts/core-ipc/envelope.schema.json"),
    include_str!("../../../../contracts/core-ipc/events.schema.json"),
    include_str!("../../../../contracts/core-ipc/lan.schema.json"),
    include_str!("../../../../contracts/core-ipc/local_models.schema.json"),
    include_str!("../../../../contracts/core-ipc/meetings.schema.json"),
    include_str!("../../../../contracts/core-ipc/pick.schema.json"),
    include_str!("../../../../contracts/core-ipc/planned/owner-pages.schema.json"),
    include_str!("../../../../contracts/core-ipc/pick-policy.schema.json"),
    include_str!("../../../../contracts/core-ipc/projects.schema.json"),
    include_str!("../../../../contracts/core-ipc/remote.schema.json"),
    include_str!("../../../../contracts/core-ipc/search.schema.json"),
    include_str!("../../../../contracts/core-ipc/session.schema.json"),
    include_str!("../../../../contracts/core-ipc/speech.schema.json"),
    include_str!("../../../../contracts/core-ipc/tasks.schema.json"),
    include_str!("../../../../contracts/core-ipc/terminals.schema.json"),
    include_str!("../../../../contracts/core-ipc/usage.schema.json"),
    include_str!("../../../../contracts/core-ipc/worktrees.schema.json"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    BadFrame,
    UnknownOp {
        id: u32,
        op: String,
    },
    InvalidArgument {
        id: u32,
        pointer: String,
    },
    TerminalControlCharacters {
        id: u32,
    },
    InvalidPickPolicy {
        id: u32,
        pointer: String,
        reason: &'static str,
    },
    Internal {
        id: u32,
        incident: Uuid,
    },
}

impl DecodeError {
    /// `BadFrame` closes the connection with a bye. The other errors reply to
    /// the request without closing the connection.
    pub fn response(self, ev: Seq) -> Option<Failure<ErrorCode>> {
        let (id, code, message, details) = match self {
            Self::BadFrame => return None,
            Self::UnknownOp { id, op } => (
                id,
                ErrorCode::UnknownOp,
                format!("{op} is not in protocol 1"),
                JsonObject::from_iter([("op".into(), op.into())]),
            ),
            Self::InvalidArgument { id, pointer } => (
                id,
                ErrorCode::InvalidArgument,
                "Invalid request argument".into(),
                JsonObject::from_iter([("pointer".into(), pointer.into())]),
            ),
            Self::InvalidPickPolicy {
                id,
                pointer,
                reason,
            } => (
                id,
                ErrorCode::InvalidPickPolicy,
                "The pick policy is invalid".into(),
                JsonObject::from_iter([
                    ("pointer".into(), pointer.into()),
                    ("reason".into(), reason.into()),
                ]),
            ),
            Self::TerminalControlCharacters { id } => (
                id,
                ErrorCode::InvalidArgument,
                "Terminal message contains control characters".into(),
                JsonObject::from_iter([
                    ("pointer".into(), "/args/text".into()),
                    ("reason".into(), "control_characters".into()),
                ]),
            ),
            Self::Internal { id, incident } => (
                id,
                ErrorCode::Internal,
                "Failed to decode a schema-valid request".into(),
                JsonObject::from_iter([("incident".into(), incident.to_string().into())]),
            ),
        };
        Some(Failure::new(
            id,
            ev,
            Error {
                code,
                message,
                retryable: false,
                admitted: false,
                details,
            },
        ))
    }
}

/// Compile the embedded protocol-1 schemas once for the service. All references
/// resolve inside the registry. Framing and connection state belong to IPC.
pub struct RequestDecoder {
    schemas: Schemas,
    base: SchemaIndex,
    requests: HashMap<&'static str, (SchemaIndex, Option<Feature>)>,
    notification: SchemaIndex,
    report: SchemaIndex,
}

#[derive(Clone, Copy)]
enum Feature {
    Agents,
    Accounts,
    CreateProject,
    Usage,
    Control,
    Tasks,
}

#[derive(Deserialize)]
struct RequestHeader<'a> {
    id: u32,
    op: &'a str,
}

fn argument_pointer(mut error: &ValidationError<'_, '_>) -> String {
    while let [cause] = error.causes.as_slice() {
        error = cause;
    }
    failed_field(error)
}

/// The pointer of the value a rule failed on, or of the one field it names.
pub(crate) fn failed_field(error: &ValidationError<'_, '_>) -> String {
    let mut path = error.instance_location.to_string();
    let member = match &error.kind {
        ErrorKind::AdditionalProperties { got } => match got.as_slice() {
            [name] => Some(name.as_ref()),
            _ => None,
        },
        ErrorKind::Required { want } => match want.as_slice() {
            [name] => Some(*name),
            _ => None,
        },
        _ => None,
    };
    if let Some(name) = member {
        path.push('/');
        path.push_str(&name.replace('~', "~0").replace('/', "~1"));
    }
    path
}

/// A compiler of embedded schemas. All references resolve among them.
pub(crate) fn compiler(sources: &[&str]) -> Result<Compiler, Box<dyn std::error::Error>> {
    let mut compiler = Compiler::new();
    compiler.use_loader(Box::new(SchemeUrlLoader::new()));
    for source in sources {
        let schema: Value = serde_json::from_str(source)?;
        let id = schema["$id"]
            .as_str()
            .expect("embedded schema has an id")
            .to_owned();
        compiler.add_resource(&id, schema)?;
    }
    Ok(compiler)
}

impl RequestDecoder {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let mut compiler = compiler(SCHEMAS)?;
        let mut schemas = Schemas::new();
        let mut compile = |reference: &str| -> Result<_, Box<dyn std::error::Error>> {
            Ok(compiler.compile(&format!("{SCHEMA_ROOT}{reference}"), &mut schemas)?)
        };

        let requests = REQUEST_SCHEMAS
            .iter()
            .map(|&(op, reference)| {
                let feature = match reference.split_once('.') {
                    _ if super::projects::CREATE_OPS.contains(&op) => Some(Feature::CreateProject),
                    Some(("agents", _)) => Some(Feature::Agents),
                    Some(("accounts", _)) => Some(Feature::Accounts),
                    Some(("control", _)) => Some(Feature::Control),
                    Some(("usage", _)) => Some(Feature::Usage),
                    Some(("tasks", _)) => Some(Feature::Tasks),
                    _ => None,
                };
                compile(reference).map(|index| (op, (index, feature)))
            })
            .collect::<Result<_, _>>()?;
        let base = compile("envelope.schema.json#/$defs/request_base")?;
        let notification = compile("terminals.schema.json#/$defs/ack_ntf")?;
        let report = compile("agents.schema.json#/$defs/report_ntf")?;
        Ok(Self {
            schemas,
            base,
            requests,
            notification,
            report,
        })
    }

    pub fn decode(&self, message: Value) -> Result<Request, DecodeError> {
        self.decode_with_agents(message, false)
    }

    pub fn decode_with_agents(&self, message: Value, agents: bool) -> Result<Request, DecodeError> {
        self.decode_with_features(message, agents, false)
    }

    pub fn decode_with_features(
        &self,
        message: Value,
        agents: bool,
        accounts: bool,
    ) -> Result<Request, DecodeError> {
        self.decode_with_all(message, agents, accounts, false, false)
    }

    /// Decode with every optional feature the connection negotiated.
    pub fn decode_with_all(
        &self,
        message: Value,
        agents: bool,
        accounts: bool,
        create_project: bool,
        usage: bool,
    ) -> Result<Request, DecodeError> {
        self.decode_with_control(message, agents, accounts, create_project, usage, false)
    }

    pub fn decode_with_control(
        &self,
        message: Value,
        agents: bool,
        accounts: bool,
        create_project: bool,
        usage: bool,
        control: bool,
    ) -> Result<Request, DecodeError> {
        self.decode_with_extensions(
            message,
            agents,
            accounts,
            create_project,
            usage,
            (control, false),
        )
    }

    pub fn decode_with_extensions(
        &self,
        message: Value,
        agents: bool,
        accounts: bool,
        create_project: bool,
        usage: bool,
        (control, tasks): (bool, bool),
    ) -> Result<Request, DecodeError> {
        let control = control && agents && accounts;
        if self.schemas.validate(&message, self.base).is_err() {
            return Err(DecodeError::BadFrame);
        }
        let RequestHeader { id, op } =
            RequestHeader::deserialize(&message).map_err(|_| DecodeError::BadFrame)?;
        let Some(&(schema, _)) = self.requests.get(op).filter(|(_, feature)| match feature {
            Some(Feature::Agents) => agents,
            Some(Feature::Accounts) => accounts,
            Some(Feature::CreateProject) => create_project,
            Some(Feature::Usage) => usage,
            Some(Feature::Control) => control,
            Some(Feature::Tasks) => tasks && agents,
            None => true,
        }) else {
            return Err(DecodeError::UnknownOp {
                id,
                op: op.to_owned(),
            });
        };
        if op == "terminal.send"
            && message["args"]["text"].as_str().is_some_and(|text| {
                text.chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
            })
        {
            return Err(DecodeError::TerminalControlCharacters { id });
        }
        if op == "agent.start" && !tasks && message["args"].get("task").is_some() {
            return Err(DecodeError::InvalidArgument {
                id,
                pointer: "/args/task".into(),
            });
        }
        if let Err(error) = self.schemas.validate(&message, schema) {
            return Err(DecodeError::InvalidArgument {
                id,
                pointer: if account_keys::accepts_key(op) {
                    "/args".into()
                } else {
                    argument_pointer(&error)
                },
            });
        }
        if !control && op == "agent.start" && message["args"].get("control").is_some() {
            return Err(DecodeError::InvalidArgument {
                id,
                pointer: "/args/control".into(),
            });
        }
        if message.get("approval").is_some()
            && (!control
                || !matches!(
                    op,
                    "agent.start"
                        | "agent.relaunch"
                        | "agent.stop"
                        | "role.remove"
                        | "role.keep"
                        | "role.reap"
                        | "worktree.create"
                        | "worktree.remove"
                        | "terminal.send"
                        | "control.session.open"
                        | "task.dispatch"
                        | "review.allow_same_maker"
                ))
        {
            return Err(DecodeError::InvalidArgument {
                id,
                pointer: "/approval".into(),
            });
        }

        if op == "terminal.send"
            && message["args"]["text"]
                .as_str()
                .is_some_and(|text| text.len() > 16_384)
        {
            return Err(DecodeError::InvalidArgument {
                id,
                pointer: "/args/text".into(),
            });
        }

        serde_json::from_value(message).map_err(|_| DecodeError::Internal {
            id,
            incident: Uuid::now_v7(),
        })
    }

    /// Invalid or unknown notifications are dropped without a response.
    pub fn decode_notification(&self, message: Value) -> Option<AckNotification> {
        if self.schemas.validate(&message, self.notification).is_err() {
            return None;
        }
        serde_json::from_value(message).ok()
    }

    pub fn decode_report(&self, message: Value) -> Option<ReportNotification> {
        self.schemas.validate(&message, self.report).ok()?;
        serde_json::from_value(message).ok()
    }
}
