//! Protocol 1 session establishment and dispatch shared by every carrier.

#[cfg(all(feature = "test-loopback", not(debug_assertions)))]
compile_error!("test-loopback cannot be enabled in a release build");

pub(crate) mod account_key;
pub(crate) mod control;
pub(crate) mod dispatch;
pub(crate) use dispatch::recover_policy;
mod local;
pub(crate) mod receipts;
mod turns;
pub(crate) mod websocket;

use std::{sync::Arc, time::Duration};

use boon::{Compiler, SchemaIndex, Schemas, SchemeUrlLoader};
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

use self::control::callers::{self, Binding};
use crate::{
    events::{Output, RequestSlot},
    lan::Via,
    supervisor::Service,
    wire::{
        JsonObject, RequestDecoder,
        common::{
            AuthScheme, Error, ErrorCode, Grant, Principal, PrincipalKind, Scope, StoreState,
        },
        control::{ControlAuthenticationReason, ControlUnavailableCause},
        session::{Bye, ByeTag, Hello, Limits, Welcome, WelcomeTag},
        terminals::LateWaits,
    },
};

pub use dispatch::Caller;
pub(crate) use dispatch::module_error;
pub(crate) use local::Local;
pub use receipts::Receipt;
pub(crate) use receipts::{
    WORKTREE_MEND_OP, WORKTREE_UNLOCK_OP, authorize as authorize_receipt, is_internal,
    operation as operation_view,
};

pub(crate) const HELLO_BYTES: u64 = 65_536;
const HANDSHAKE_WRITE_BOUND: Duration = Duration::from_secs(1);
/// How long the connections that a phone's new one replaced stay open after its welcome. Until
/// then its page attaches its terminals again and takes their size over (core IPC §4.5.6); a
/// terminal it no longer shows gives the size back afterwards. The close itself waits up to
/// `HANDSHAKE_WRITE_BOUND` for a phone that is not there, so another device has its size back
/// within 5 s.
pub(crate) const REPLACED_BOUND: Duration = Duration::from_secs(3);

pub fn default_limits() -> Limits {
    Limits {
        max_frame_bytes: 4_194_304,
        max_inflight: 64,
        max_input_bytes: 65_536,
        input_queue_bytes: 1_048_576,
        max_snapshot_bytes: 2_097_152,
        journal_events: 10_000,
        journal_ms: 600_000,
        max_sub_pending: 2_000,
        max_outbound_bytes: 16_777_216,
        hello_timeout_ms: 5_000,
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Fault {
    BadFrame(&'static str),
    FrameTooLarge(u64),
    UnsupportedVersion,
    Unauthenticated,
    ControlAuthentication(ControlAuthenticationReason, Option<ControlUnavailableCause>),
    SessionExpired(String),
    /// The core is starting, and its store is not open yet (core IPC §1.3).
    NotReady,
    /// The core is degraded, and its store cannot be used (core IPC §1.3).
    StoreUnavailable(StoreState),
    TooManyRequests(u64),
    CursorExpired,
    ResponseTooLarge(u64),
    ShuttingDown,
    SlowConsumer,
    /// The owner disconnected the device this connection belongs to (core IPC §4.7).
    CapabilityRevoked,
}

impl Fault {
    pub(crate) fn into_error(self) -> Error<ErrorCode> {
        use ErrorCode as Code;
        let (code, message, retryable, details) = match self {
            Self::BadFrame(reason) => (
                Code::BadFrame,
                "Invalid protocol frame",
                false,
                json!({"reason": reason}),
            ),
            Self::FrameTooLarge(limit) => (
                Code::FrameTooLarge,
                "Frame exceeds the size limit",
                false,
                json!({"limit": limit}),
            ),
            Self::UnsupportedVersion => (
                Code::UnsupportedVersion,
                "No common protocol version",
                false,
                json!({"supported": [1]}),
            ),
            Self::Unauthenticated => (
                Code::Unauthenticated,
                "Authentication failed",
                false,
                json!({}),
            ),
            Self::ControlAuthentication(reason, cause) => (
                Code::Unauthenticated,
                "Authentication failed",
                false,
                cause.map_or_else(
                    || json!({"reason": reason}),
                    |cause| json!({"reason": reason, "cause": cause}),
                ),
            ),
            Self::SessionExpired(name) => (
                Code::SessionExpired,
                "The CLI session expired",
                false,
                json!({"name": name}),
            ),
            Self::NotReady => (
                Code::NotReady,
                "The core is starting",
                true,
                json!({"retry_after_ms": 100}),
            ),
            Self::StoreUnavailable(state) => (
                Code::StoreUnavailable,
                "The store is unavailable",
                false,
                json!({"state": state}),
            ),
            Self::TooManyRequests(limit) => (
                Code::TooManyRequests,
                "Too many requests in flight",
                true,
                json!({"limit": limit}),
            ),
            Self::CursorExpired => (
                Code::CursorExpired,
                "The cursor is outside this instance's journal",
                false,
                json!({}),
            ),
            Self::ResponseTooLarge(limit) => (
                Code::ResponseTooLarge,
                "Response exceeds the frame limit",
                false,
                json!({"limit": limit}),
            ),
            Self::ShuttingDown => (Code::ShuttingDown, "The core is stopping", true, json!({})),
            Self::SlowConsumer => (
                Code::SlowConsumer,
                "The connection's outbound queue is full",
                true,
                json!({}),
            ),
            Self::CapabilityRevoked => (
                Code::CapabilityRevoked,
                "The connection was revoked",
                false,
                json!({}),
            ),
        };
        error(code, message, retryable, details)
    }

    /// The WebSocket close code (§2.3), also the QUIC application close code of the remote
    /// endpoint (§4.8).
    pub(crate) fn close_code(&self) -> u16 {
        match self {
            Self::Unauthenticated
            | Self::ControlAuthentication(..)
            | Self::SessionExpired(_)
            | Self::CapabilityRevoked => 1008,
            Self::FrameTooLarge(_) => 1009,
            Self::ShuttingDown => 4001,
            Self::UnsupportedVersion => 4002,
            Self::SlowConsumer => 4004,
            _ => 4003,
        }
    }

    pub(crate) fn bye(&self) -> String {
        let cause = self.clone().into_error();
        let code = serde_json::to_value(cause.code).expect("error code serializes");
        serde_json::to_string(&Bye {
            t: ByeTag::Bye,
            code: code.as_str().expect("error code is a string").into(),
            message: cause.message,
            reconnect_after_ms: cause.retryable.then_some(250),
            details: (!cause.details.is_empty()).then_some(cause.details),
        })
        .expect("bye serializes")
    }
}

pub(crate) fn error(
    code: ErrorCode,
    message: &str,
    retryable: bool,
    details: Value,
) -> Error<ErrorCode> {
    Error {
        code,
        message: message.into(),
        retryable,
        admitted: false,
        details: details
            .as_object()
            .expect("error details are an object")
            .clone(),
    }
}

pub(crate) fn internal() -> Error<ErrorCode> {
    error(
        ErrorCode::Internal,
        "The operation could not be completed",
        false,
        json!({"incident": Uuid::now_v7()}),
    )
}

pub(crate) fn not_found(kind: &str, id: impl ToString) -> Error<ErrorCode> {
    error(
        ErrorCode::NotFound,
        "No such entity",
        false,
        json!({"kind": kind, "id": id.to_string()}),
    )
}

pub(crate) fn object(value: impl serde::Serialize) -> JsonObject {
    match serde_json::to_value(value).expect("wire object serializes") {
        Value::Object(fields) => fields,
        _ => unreachable!("expected a wire object"),
    }
}

pub(crate) struct Decoder {
    pub requests: RequestDecoder,
    schemas: Schemas,
    hello: SchemaIndex,
}

impl Decoder {
    pub(crate) fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let requests = RequestDecoder::new()?;
        let mut compiler = Compiler::new();
        compiler.use_loader(Box::new(SchemeUrlLoader::new()));
        for data in [
            include_str!("../../../../contracts/core-ipc/common.schema.json"),
            include_str!("../../../../contracts/core-ipc/session.schema.json"),
        ] {
            let schema: Value = serde_json::from_str(data)?;
            let id = schema["$id"]
                .as_str()
                .expect("embedded schema id")
                .to_owned();
            compiler.add_resource(&id, schema)?;
        }
        let mut schemas = Schemas::new();
        let hello = compiler.compile(
            "https://ade.invalid/core-ipc/v1/session.schema.json#/$defs/hello",
            &mut schemas,
        )?;
        Ok(Self {
            requests,
            schemas,
            hello,
        })
    }

    fn hello(&self, value: Value) -> Result<Hello, Fault> {
        if value.get("t").and_then(Value::as_str) != Some("hello") {
            return Err(Fault::BadFrame("before_welcome"));
        }
        self.schemas
            .validate(&value, self.hello)
            .map_err(|_| Fault::BadFrame("syntax"))?;
        let hello: Hello = serde_json::from_value(value).map_err(|_| Fault::BadFrame("syntax"))?;
        if !hello.protocol.versions.contains(&1) {
            return Err(Fault::UnsupportedVersion);
        }
        Ok(hello)
    }
}

pub(crate) enum Authentication {
    /// The local endpoint, with the parent of the kernel's peer process, read at accept time while
    /// the peer runs (a hook forwarder's parent is the process that ran the hook, homes.md 3.3). On
    /// Windows, where a shell stays between the two, it is the process that started that shell.
    LocalPeer {
        pid: Option<u32>,
        parent: Option<crate::homes::codex_process::ProcessStamp>,
    },
    #[cfg(test)]
    Peer(Option<crate::homes::codex_process::ProcessStamp>),
    /// The LAN listener (core IPC §4.7): a paired device's token, or a browser that is pairing.
    Lan,
    /// The remote endpoint (core IPC §4.8): the endpoint id the QUIC handshake proved, paired or
    /// pairing.
    Remote(String),
    #[cfg(feature = "test-loopback")]
    Loopback(Arc<str>),
}

/// What a paired device may call: everything of protocol 1 except the LAN family, which only the
/// owner at the machine uses, and `core.reload_environment`, which runs the owner's login shell
/// and no screen of the browser asks for (core IPC §4.7).
pub(crate) const PHONE_OPS: &[&str] = &[
    "core.set_close_behavior",
    "core.dismiss_restore_summary",
    "core.status",
    "core.autostart",
    "core.set_autostart",
    "events.subscribe",
    "events.unsubscribe",
    "operation.get",
    "local_models.get",
    "local_models.action",
    "search.query",
    "project.list",
    "project.ci",
    crate::wire::projects::BRANCHES_READ,
    crate::wire::projects::BRANCH_PREPARE,
    "project.register",
    "project.remove",
    "project.run.show",
    "project.run.set",
    "project.run.clear",
    "project.run.start",
    "project.run.stop",
    "worktree.list",
    "worktree.create",
    "worktree.remove",
    "worktree.pin",
    "worktree.cleanup.plan",
    "worktree.cleanup.log",
    "worktree.changes",
    "worktree.commits",
    "terminal.list",
    "terminal.create",
    "terminal.attach",
    "terminal.detach",
    "terminal.input",
    "terminal.resize",
    "terminal.signal",
    "terminal.rename",
    "terminal.close",
    "terminal.respawn",
    "stream.ack",
];

/// The one operation a browser that is pairing may call.
pub(crate) const PAIRING_OPS: &[&str] = &["device.pair"];

/// The one operation an endpoint that is pairing through the relay may call (§4.8).
pub(crate) const REMOTE_PAIRING_OPS: &[&str] = &["remote.pair"];

fn pairing_ops(principal: &Principal) -> &'static [&'static str] {
    if principal.via == AuthScheme::RemotePairing {
        REMOTE_PAIRING_OPS
    } else {
        PAIRING_OPS
    }
}

#[derive(Clone, Copy, Default)]
struct Features {
    agents: bool,
    codex_task_starts: bool,
    accounts: bool,
    confirm_full_limit: bool,
    confirm_unknown_limit: bool,
    account_pace: bool,
    account_model_catalog: bool,
    account_model_catalog_passive: bool,
    account_profile_recovery: bool,
    account_profile_status: bool,
    account_plan: bool,
    account_plan_all: bool,
    account_limit_policy: bool,
    start_bound: bool,
    claude_copy_approval: bool,
    local_model_try: bool,
    create_project: bool,
    usage: bool,
    control: bool,
    tasks: bool,
    task_diff: bool,
    not_done: bool,
    wait_end: bool,
    strictness: bool,
    window_close: bool,
    restore_limit_unknown: bool,
    restore_next_check: bool,
    project_run: bool,
    owner_pages: bool,
    worktree_cleanup: bool,
    worktree_changes: bool,
    worktree_commits: bool,
    project_branches: bool,
    project_memory: bool,
    terminal_files: bool,
    attachments: bool,
    agent_answer: bool,
    letters_held: bool,
    late_waits: LateWaits,
}

impl Features {
    fn requested(names: &[String]) -> Self {
        let has = |name| names.iter().any(|feature| feature == name);
        Self {
            agents: has(crate::wire::agents::FEATURE),
            codex_task_starts: has(crate::wire::agents::CODEX_TASK_STARTS_FEATURE),
            accounts: has(crate::wire::accounts::FEATURE),
            confirm_full_limit: has(crate::wire::accounts::CONFIRM_FULL_LIMIT_FEATURE),
            confirm_unknown_limit: has(crate::wire::accounts::CONFIRM_UNKNOWN_LIMIT_FEATURE),
            account_pace: has(crate::wire::accounts::PACE_FEATURE),
            account_model_catalog: has(crate::wire::accounts::FEATURE)
                && has(crate::wire::accounts::MODEL_CATALOG_FEATURE),
            account_model_catalog_passive: has(crate::wire::accounts::PASSIVE_CATALOG_FEATURE),
            account_profile_recovery: has(crate::wire::accounts::PROFILE_RECOVERY_FEATURE),
            account_profile_status: has(crate::wire::accounts::FEATURE)
                && has(crate::wire::accounts::MODEL_CATALOG_FEATURE)
                && has(crate::wire::accounts::PROFILE_STATUS_FEATURE),
            account_plan: has(crate::wire::accounts::PLAN_FEATURE),
            account_plan_all: has(crate::wire::accounts::PLAN_ALL_FEATURE),
            account_limit_policy: has(crate::accounts::limit_policy::FEATURE),
            start_bound: has(crate::wire::accounts::START_BOUND_FEATURE),
            claude_copy_approval: has(crate::wire::accounts::CLAUDE_COPY_APPROVAL_FEATURE),
            local_model_try: has(crate::wire::local_models::TRY_FEATURE),
            create_project: has(crate::wire::projects::CREATE_FEATURE),
            usage: has(crate::wire::usage::FEATURE),
            control: has(crate::wire::control::FEATURE),
            tasks: has(crate::wire::tasks::FEATURE),
            task_diff: has(crate::wire::tasks::DIFF_FEATURE),
            not_done: has(crate::wire::tasks::NOT_DONE_FEATURE),
            wait_end: has(crate::wire::tasks::WAIT_END_FEATURE),
            strictness: has(crate::wire::strictness::FEATURE),
            window_close: has(crate::wire::session::WINDOW_CLOSE_FEATURE),
            restore_limit_unknown: has(crate::wire::session::RESTORE_LIMIT_UNKNOWN_FEATURE),
            restore_next_check: has(crate::wire::session::RESTORE_NEXT_CHECK_FEATURE),
            project_run: has(crate::wire::project_run::FEATURE),
            owner_pages: has("owner_pages"),
            worktree_cleanup: has(crate::wire::worktrees::CLEANUP_FEATURE),
            worktree_changes: has(crate::wire::worktrees::CHANGES_FEATURE),
            worktree_commits: has(crate::wire::worktrees::COMMITS_FEATURE),
            project_branches: has(crate::wire::projects::BRANCHES_FEATURE),
            project_memory: has(crate::wire::projects::MEMORY_FEATURE),
            terminal_files: has(crate::wire::terminals::FILE_FEATURE),
            attachments: has(crate::wire::attachments::FEATURE),
            agent_answer: has(crate::wire::agents::ANSWER_FEATURE),
            letters_held: has(crate::wire::agents::LETTERS_HELD_FEATURE),
            late_waits: LateWaits {
                unread: has(crate::wire::terminals::UNREAD_WAIT_FEATURE),
                unread_routing: has(crate::wire::terminals::UNREAD_WAIT_ROUTING_FEATURE),
                read_waiting_mail: has(crate::wire::terminals::READ_WAITING_MAIL_FEATURE),
                try_failed: has(crate::wire::terminals::TRY_FAILED_WAIT_FEATURE),
                payer_changed: has(crate::wire::terminals::PAYER_CHANGED_WAIT_FEATURE),
                key_sign_in: has(crate::wire::terminals::KEY_SIGN_IN_WAIT_FEATURE),
                limit_goes_on: has(crate::wire::terminals::LIMIT_GOES_ON_FEATURE),
                refused_starts: has(crate::wire::agents::REFUSED_STARTS_FEATURE),
            },
        }
    }
}

/// The grants `welcome` announces; `granted` enforces the same lists.
fn grants(principal: &Principal, features: Features) -> Vec<Grant> {
    let Features {
        agents,
        codex_task_starts: _,
        accounts,
        confirm_full_limit: _,
        confirm_unknown_limit: _,
        account_pace,
        account_model_catalog,
        account_model_catalog_passive: _,
        account_profile_recovery: _,
        account_profile_status: _,
        account_plan: _,
        account_plan_all: _,
        account_limit_policy,
        start_bound: _,
        claude_copy_approval: _,
        local_model_try: _,
        create_project,
        usage,
        tasks,
        task_diff,
        not_done,
        wait_end: _,
        strictness,
        control,
        window_close,
        restore_limit_unknown: _,
        restore_next_check: _,
        project_run,
        owner_pages,
        worktree_cleanup,
        worktree_changes,
        worktree_commits,
        project_branches,
        project_memory: _,
        terminal_files: _,
        attachments,
        agent_answer,
        letters_held,
        late_waits: _,
    } = features;
    let ops: &[&str] = match principal.kind {
        PrincipalKind::Owner => &["*"],
        PrincipalKind::Phone => PHONE_OPS,
        PrincipalKind::Pairing => pairing_ops(principal),
        _ => &[],
    };
    let account_ops = if accounts && principal.kind == PrincipalKind::Phone {
        crate::wire::accounts::OPS
    } else {
        &[]
    };
    let agent_ops = if agents && principal.kind == PrincipalKind::Phone {
        crate::wire::agents::OPS
    } else {
        &[]
    };
    // The principals are those of `project.register` (projects.md 2).
    let create_ops = if create_project && principal.kind == PrincipalKind::Phone {
        crate::wire::projects::CREATE_OPS
    } else {
        &[]
    };
    // A paired phone that negotiated `usage` gets its usage operations (usage.md 5.1).
    let usage_ops = if usage && principal.kind == PrincipalKind::Phone {
        crate::wire::usage::OPS
    } else {
        &[]
    };
    let task_ops = if tasks && principal.kind == PrincipalKind::Phone {
        crate::wire::tasks::OPS
    } else {
        &[]
    };
    vec![Grant {
        ops: ops
            .iter()
            .filter(|op| {
                window_close
                    || !matches!(
                        **op,
                        "core.set_close_behavior" | "core.dismiss_restore_summary"
                    )
            })
            .filter(|op| project_run || !crate::wire::project_run::OPS.contains(op))
            .filter(|op| worktree_cleanup || !crate::wire::worktrees::CLEANUP_OPS.contains(op))
            .filter(|op| worktree_changes || **op != crate::wire::worktrees::CHANGES_OP)
            .filter(|op| worktree_commits || **op != crate::wire::worktrees::COMMITS_OP)
            .filter(|op| project_branches || **op != crate::wire::projects::BRANCHES_READ)
            .filter(|op| {
                (project_branches && tasks && granted(principal, "task.policy.set"))
                    || **op != crate::wire::projects::BRANCH_PREPARE
            })
            .chain(
                (owner_pages && principal.kind == PrincipalKind::Phone)
                    .then_some(dispatch::owner_pages::PHONE_OPS)
                    .into_iter()
                    .flatten(),
            )
            .chain(usage_ops)
            // The account grant describes authority; dispatch also checks the negotiated feature.
            .chain(account_ops.iter().filter(|op| {
                account_limit_policy
                    || !matches!(
                        **op,
                        crate::accounts::limit_policy::GET | crate::accounts::limit_policy::SET
                    )
            }))
            .chain(
                (account_pace && principal.kind == PrincipalKind::Phone)
                    .then_some(&crate::wire::accounts::PACE_SET),
            )
            .chain(
                (account_model_catalog && principal.kind == PrincipalKind::Phone)
                    .then_some(&crate::wire::accounts::MODEL_CATALOG_REFRESH),
            )
            .chain(
                agent_ops
                    .iter()
                    .filter(|op| agent_answer || !crate::wire::agents::ANSWER_OPS.contains(op))
                    .filter(|op| letters_held || **op != crate::wire::agents::GO_ON_OP),
            )
            .chain(
                (features.late_waits.refused_starts && principal.kind == PrincipalKind::Phone)
                    .then_some(crate::wire::agents::REFUSED_START_OPS)
                    .into_iter()
                    .flatten(),
            )
            .chain(
                (attachments && principal.kind == PrincipalKind::Phone)
                    .then_some(&crate::wire::attachments::OP),
            )
            .chain(create_ops)
            .chain(task_ops.iter().filter(|op| {
                task_phone_op(op)
                    && (task_diff || **op != crate::wire::tasks::DIFF_OP)
                    && (not_done || **op != crate::wire::tasks::NOT_DONE_OP)
                    && (strictness || !crate::wire::strictness::OPS.contains(op))
            }))
            .chain(
                (control && principal.kind == PrincipalKind::Phone)
                    .then_some(crate::wire::control::PHONE_OPS)
                    .into_iter()
                    .flatten(),
            )
            .map(|op| (*op).to_owned())
            .collect(),
        scope: Scope::All,
    }]
}

#[cfg(test)]
pub(crate) fn welcome(
    service: &Service,
    principal: &Principal,
    agents_requested: bool,
    accounts_requested: bool,
) -> Welcome {
    welcome_with(
        service,
        principal,
        Features {
            agents: agents_requested,
            accounts: accounts_requested,
            ..Features::default()
        },
    )
}

fn welcome_with(service: &Service, principal: &Principal, requested: Features) -> Welcome {
    // The owner's paired phone and browsers run agents as the window does (adapters.md 9).
    let owner = matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone);
    let extension_caller = owner
        || principal.kind == PrincipalKind::Cli
        || (principal.kind == PrincipalKind::Role
            && (principal.set.is_some() || principal.via == AuthScheme::Peer));
    let agents = requested.agents && extension_caller;
    let accounts = requested.accounts && extension_caller;
    let confirm_full_limit = requested.confirm_full_limit && agents && accounts && owner;
    let confirm_unknown_limit = requested.confirm_unknown_limit && agents && accounts && owner;
    let account_pace = requested.account_pace && accounts && owner;
    let account_model_catalog = requested.account_model_catalog && accounts && owner;
    let account_model_catalog_passive =
        requested.account_model_catalog_passive && account_model_catalog;
    let account_profile_status = requested.account_profile_status && account_model_catalog;
    let account_profile_recovery = requested.account_profile_recovery
        && account_profile_status
        && principal.kind == PrincipalKind::Owner
        && principal.via == AuthScheme::Peer;
    let account_plan = requested.account_plan && accounts && owner;
    let account_plan_all = requested.account_plan_all && account_plan;
    let account_limit_policy = requested.account_limit_policy && accounts && owner;
    let start_bound = requested.start_bound && accounts && owner;
    let claude_copy_approval = requested.claude_copy_approval && account_plan;
    let local_model_try = requested.local_model_try && principal.kind == PrincipalKind::Owner;
    // The owner and paired phones need `agents` and `accounts` to create projects (projects.md 2).
    let create_project =
        owner && requested.create_project && agents && accounts && service.offers_create_project();
    // The core offers `usage` only with `agents` and `accounts`, as its results carry their types (usage.md 5.1).
    let usage = requested.usage && agents && accounts;
    let tasks = requested.tasks && agents;
    let task_diff = tasks && requested.task_diff;
    let not_done = tasks && requested.not_done;
    let wait_end = tasks && requested.wait_end;
    let strictness = tasks && requested.strictness;
    let window_close = requested.window_close && owner;
    let restore_limit_unknown = window_close && requested.restore_limit_unknown;
    let restore_next_check = requested.restore_next_check && owner && agents;
    let project_run = requested.project_run;
    let worktree_cleanup = requested.worktree_cleanup && extension_caller;
    let worktree_changes = requested.worktree_changes && extension_caller;
    let worktree_commits = requested.worktree_commits && extension_caller;
    let project_branches = owner && requested.project_branches;
    // A file opens in an editor on this machine, so only the window here asks where it is.
    let terminal_files = requested.terminal_files && principal.kind == PrincipalKind::Owner;
    // An agent never answers for the person, so no role and no `ade` caller gets it.
    let attachments = requested.attachments && agents && owner;
    let agent_answer = requested.agent_answer && agents && owner;
    let letters_held = requested.letters_held && agents && owner;
    let late_waits = LateWaits {
        unread: requested.late_waits.unread && agents && owner,
        unread_routing: requested.late_waits.unread_routing
            && requested.late_waits.unread
            && agents
            && owner,
        read_waiting_mail: requested.late_waits.read_waiting_mail
            && requested.late_waits.unread
            && agents
            && accounts
            && owner,
        try_failed: requested.late_waits.try_failed && agents && owner,
        payer_changed: requested.late_waits.payer_changed && agents && owner,
        key_sign_in: requested.late_waits.key_sign_in && agents && accounts && owner,
        limit_goes_on: requested.late_waits.limit_goes_on && agents && accounts && owner,
        refused_starts: requested.late_waits.refused_starts
            && agents
            && accounts
            && owner
            && principal.project_id.is_none(),
    };
    let control = requested.control
        && agents
        && accounts
        && (service.control_availability.available || principal.via == AuthScheme::LoopbackToken);
    let project_memory = principal.kind == PrincipalKind::Owner
        && principal.via == AuthScheme::Peer
        && control
        && requested.project_memory;
    let owner_pages = requested.owner_pages
        && (owner
            || (control
                && principal.kind == PrincipalKind::Role
                && principal.via == AuthScheme::RoleCapability));
    Welcome {
        t: WelcomeTag::Welcome,
        protocol: 1,
        core: service.status_data().core,
        features: agents
            .then(|| crate::wire::agents::FEATURE.to_owned())
            .into_iter()
            .chain(
                (agents && owner && requested.codex_task_starts)
                    .then(|| crate::wire::agents::CODEX_TASK_STARTS_FEATURE.to_owned()),
            )
            .chain(accounts.then(|| crate::wire::accounts::FEATURE.to_owned()))
            .chain(
                confirm_full_limit
                    .then(|| crate::wire::accounts::CONFIRM_FULL_LIMIT_FEATURE.to_owned()),
            )
            .chain(
                confirm_unknown_limit
                    .then(|| crate::wire::accounts::CONFIRM_UNKNOWN_LIMIT_FEATURE.to_owned()),
            )
            .chain(
                account_model_catalog
                    .then(|| crate::wire::accounts::MODEL_CATALOG_FEATURE.to_owned()),
            )
            .chain(
                account_model_catalog_passive
                    .then(|| crate::wire::accounts::PASSIVE_CATALOG_FEATURE.to_owned()),
            )
            .chain(
                account_profile_status
                    .then(|| crate::wire::accounts::PROFILE_STATUS_FEATURE.to_owned()),
            )
            .chain(
                account_profile_recovery
                    .then(|| crate::wire::accounts::PROFILE_RECOVERY_FEATURE.to_owned()),
            )
            .chain(account_pace.then(|| crate::wire::accounts::PACE_FEATURE.to_owned()))
            .chain(account_plan.then(|| crate::wire::accounts::PLAN_FEATURE.to_owned()))
            .chain(account_plan_all.then(|| crate::wire::accounts::PLAN_ALL_FEATURE.to_owned()))
            .chain(account_limit_policy.then(|| crate::accounts::limit_policy::FEATURE.to_owned()))
            .chain(start_bound.then(|| crate::wire::accounts::START_BOUND_FEATURE.to_owned()))
            .chain(
                claude_copy_approval
                    .then(|| crate::wire::accounts::CLAUDE_COPY_APPROVAL_FEATURE.to_owned()),
            )
            .chain(local_model_try.then(|| crate::wire::local_models::TRY_FEATURE.to_owned()))
            .chain(create_project.then(|| crate::wire::projects::CREATE_FEATURE.to_owned()))
            .chain(usage.then(|| crate::wire::usage::FEATURE.to_owned()))
            .chain(tasks.then(|| crate::wire::tasks::FEATURE.to_owned()))
            .chain(task_diff.then(|| crate::wire::tasks::DIFF_FEATURE.to_owned()))
            .chain(not_done.then(|| crate::wire::tasks::NOT_DONE_FEATURE.to_owned()))
            .chain(wait_end.then(|| crate::wire::tasks::WAIT_END_FEATURE.to_owned()))
            .chain(strictness.then(|| crate::wire::strictness::FEATURE.to_owned()))
            .chain(control.then(|| crate::wire::control::FEATURE.to_owned()))
            .chain(owner_pages.then(|| "owner_pages".to_owned()))
            .chain(project_run.then(|| crate::wire::project_run::FEATURE.to_owned()))
            .chain(worktree_cleanup.then(|| crate::wire::worktrees::CLEANUP_FEATURE.to_owned()))
            .chain(worktree_changes.then(|| crate::wire::worktrees::CHANGES_FEATURE.to_owned()))
            .chain(worktree_commits.then(|| crate::wire::worktrees::COMMITS_FEATURE.to_owned()))
            .chain(project_branches.then(|| crate::wire::projects::BRANCHES_FEATURE.to_owned()))
            .chain(project_memory.then(|| crate::wire::projects::MEMORY_FEATURE.to_owned()))
            .chain(terminal_files.then(|| crate::wire::terminals::FILE_FEATURE.to_owned()))
            .chain(attachments.then(|| crate::wire::attachments::FEATURE.to_owned()))
            .chain(agent_answer.then(|| crate::wire::agents::ANSWER_FEATURE.to_owned()))
            .chain(letters_held.then(|| crate::wire::agents::LETTERS_HELD_FEATURE.to_owned()))
            .chain(
                (late_waits.unread).then(|| crate::wire::terminals::UNREAD_WAIT_FEATURE.to_owned()),
            )
            .chain(
                late_waits
                    .unread_routing
                    .then(|| crate::wire::terminals::UNREAD_WAIT_ROUTING_FEATURE.to_owned()),
            )
            .chain(
                late_waits
                    .read_waiting_mail
                    .then(|| crate::wire::terminals::READ_WAITING_MAIL_FEATURE.to_owned()),
            )
            .chain(
                (late_waits.try_failed)
                    .then(|| crate::wire::terminals::TRY_FAILED_WAIT_FEATURE.to_owned()),
            )
            .chain(
                (late_waits.payer_changed)
                    .then(|| crate::wire::terminals::PAYER_CHANGED_WAIT_FEATURE.to_owned()),
            )
            .chain(
                late_waits
                    .key_sign_in
                    .then(|| crate::wire::terminals::KEY_SIGN_IN_WAIT_FEATURE.to_owned()),
            )
            .chain(window_close.then(|| crate::wire::session::WINDOW_CLOSE_FEATURE.to_owned()))
            .chain(
                restore_limit_unknown
                    .then(|| crate::wire::session::RESTORE_LIMIT_UNKNOWN_FEATURE.to_owned()),
            )
            .chain(
                restore_next_check
                    .then(|| crate::wire::session::RESTORE_NEXT_CHECK_FEATURE.to_owned()),
            )
            .chain(
                late_waits
                    .limit_goes_on
                    .then(|| crate::wire::terminals::LIMIT_GOES_ON_FEATURE.to_owned()),
            )
            .chain(
                late_waits
                    .refused_starts
                    .then(|| crate::wire::agents::REFUSED_STARTS_FEATURE.to_owned()),
            )
            .collect(),
        limits: service.limits.clone(),
        principal: principal.clone(),
        grants: grants(
            principal,
            Features {
                agents,
                codex_task_starts: requested.codex_task_starts,
                accounts,
                confirm_full_limit,
                confirm_unknown_limit,
                account_pace,
                account_model_catalog,
                account_model_catalog_passive,
                account_profile_recovery,
                account_profile_status,
                account_plan,
                account_plan_all,
                account_limit_policy,
                start_bound,
                claude_copy_approval,
                local_model_try,
                create_project,
                usage,
                tasks,
                task_diff,
                not_done,
                wait_end,
                strictness,
                control,
                window_close,
                restore_limit_unknown,
                restore_next_check,
                project_run,
                owner_pages,
                worktree_cleanup,
                worktree_changes,
                worktree_commits,
                project_branches,
                project_memory,
                terminal_files,
                attachments,
                agent_answer,
                letters_held,
                late_waits,
            },
        ),
        session: None,
    }
}

fn task_phone_op(op: &str) -> bool {
    op != "mail.inbox"
}

/// Whether the principal can receive a grant for `op` (core IPC §2.6 step 5).
/// Feature negotiation is enforced by the dispatcher before checking the grant.
pub(crate) fn granted(principal: &Principal, op: &str) -> bool {
    match principal.kind {
        PrincipalKind::Owner => true,
        PrincipalKind::Phone => {
            PHONE_OPS.contains(&op)
                || op == crate::wire::attachments::OP
                || crate::wire::accounts::OPS.contains(&op)
                || op == crate::wire::accounts::PACE_SET
                || op == crate::wire::accounts::MODEL_CATALOG_REFRESH
                || crate::wire::agents::OPS.contains(&op)
                || crate::wire::agents::REFUSED_START_OPS.contains(&op)
                || crate::wire::projects::CREATE_OPS.contains(&op)
                || crate::wire::usage::OPS.contains(&op)
                || (task_phone_op(op) && crate::wire::tasks::OPS.contains(&op))
        }
        PrincipalKind::Pairing => pairing_ops(principal).contains(&op),
        _ => false,
    }
}

impl Authentication {
    fn local(&self) -> bool {
        match self {
            Self::LocalPeer { .. } => true,
            #[cfg(test)]
            Self::Peer(_) => true,
            _ => false,
        }
    }

    fn parent(&self) -> Option<crate::homes::codex_process::ProcessStamp> {
        match self {
            Self::LocalPeer { parent, .. } => *parent,
            #[cfg(test)]
            Self::Peer(parent) => *parent,
            _ => None,
        }
    }

    fn principal(&self, service: &Service, hello: &Hello) -> Result<(Principal, Binding), Fault> {
        let principal = match self {
            Self::LocalPeer { pid, .. } => return callers::local(service, hello, *pid),
            Self::Lan => lan_principal(service, hello)?,
            Self::Remote(endpoint_id) => remote_principal(service, endpoint_id, hello)?,
            #[cfg(test)]
            Self::Peer(_)
                if hello
                    .auth
                    .as_ref()
                    .is_none_or(|auth| auth.scheme == AuthScheme::Peer && auth.proof.is_none()) =>
            {
                owner_principal(AuthScheme::Peer)
            }
            #[cfg(feature = "test-loopback")]
            Self::Loopback(secret)
                if hello.auth.as_ref().is_some_and(|auth| {
                    auth.scheme == AuthScheme::LoopbackToken
                        && auth
                            .proof
                            .as_ref()
                            .is_some_and(|proof| websocket::token_matches(secret, proof))
                }) =>
            {
                owner_principal(AuthScheme::LoopbackToken)
            }
            #[allow(unreachable_patterns)]
            _ => return Err(Fault::Unauthenticated),
        };
        Ok((principal, Binding::default()))
    }
}

fn owner_principal(via: AuthScheme) -> Principal {
    Principal {
        kind: PrincipalKind::Owner,
        via,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    }
}

fn lan_principal(service: &Service, hello: &Hello) -> Result<Principal, Fault> {
    let (kind, via, device_id) = match &hello.auth {
        Some(auth) if auth.scheme == AuthScheme::PhoneSession => {
            let proof = auth.proof.as_deref().ok_or(Fault::Unauthenticated)?;
            let device = service
                .lan
                .authenticate(proof)
                .ok_or(Fault::Unauthenticated)?;
            (PrincipalKind::Phone, AuthScheme::PhoneSession, Some(device))
        }
        Some(auth) if auth.scheme == AuthScheme::PhonePairing && auth.proof.is_none() => {
            (PrincipalKind::Pairing, AuthScheme::PhonePairing, None)
        }
        _ => return Err(Fault::Unauthenticated),
    };
    Ok(Principal {
        kind,
        via,
        role_id: None,
        project_id: None,
        generation: None,
        device_id,
        set: None,
        session: None,
    })
}

/// The endpoint id is the credential: a paired id gets the phone's grants with `remote-session`,
/// any id may pair with `remote-pairing`; neither carries a proof (§4.8).
fn remote_principal(
    service: &Service,
    endpoint_id: &str,
    hello: &Hello,
) -> Result<Principal, Fault> {
    let auth = hello.auth.as_ref().ok_or(Fault::Unauthenticated)?;
    if auth.proof.is_some() {
        return Err(Fault::Unauthenticated);
    }
    let (kind, via, device_id) = match auth.scheme {
        AuthScheme::RemoteSession => {
            let device = service
                .lan
                .remote_device(endpoint_id)
                .ok_or(Fault::Unauthenticated)?;
            (
                PrincipalKind::Phone,
                AuthScheme::RemoteSession,
                Some(device),
            )
        }
        AuthScheme::RemotePairing => (PrincipalKind::Pairing, AuthScheme::RemotePairing, None),
        _ => return Err(Fault::Unauthenticated),
    };
    Ok(Principal {
        kind,
        via,
        role_id: None,
        project_id: None,
        generation: None,
        device_id,
        set: None,
        session: None,
    })
}

pub(crate) enum Receive {
    Text(String),
    Fault(Fault),
    End,
}

pub(crate) trait Carrier: Send {
    async fn receive(&mut self, limit: u64) -> Receive;
    async fn send(&mut self, text: &str) -> std::io::Result<()>;
    async fn send_binary(&mut self, data: &[u8]) -> std::io::Result<()>;
    async fn close(&mut self, fault: Fault);
}

pub(crate) async fn connection(
    service: Arc<Service>,
    mut carrier: impl Carrier,
    auth: Authentication,
    remaining_hello_time: Duration,
) {
    let hello = match timeout(remaining_hello_time, carrier.receive(HELLO_BYTES)).await {
        Ok(Receive::Text(text)) => match parse(&text) {
            Ok(frame) if frame["t"] == account_key::REQUEST => {
                account_key::serve(service, &mut carrier, auth, frame).await;
                return;
            }
            frame => frame.and_then(|frame| service.decoder.hello(frame)),
        },
        Ok(Receive::Fault(fault)) => Err(fault),
        Ok(Receive::End) => return,
        Err(_) => Err(Fault::BadFrame("before_welcome")),
    };
    // The forwarder (adapters.md 3) and the sandbox use the local endpoint only.
    let local = auth.local();
    let peer_parent = auth.parent();
    let authenticating = service.clone();
    let negotiated = tokio::task::spawn_blocking(move || {
        hello.and_then(|hello| {
            let mut requested = Features::requested(&hello.features);
            requested.account_profile_recovery &= local;
            let sandbox = local
                && requested.agents
                && hello.features.iter().any(|feature| feature == "sandbox")
                && crate::projects::sandbox::available(authenticating.platform.paths.as_ref());
            let size_owner = hello
                .features
                .iter()
                .any(|feature| feature == crate::wire::terminals::SIZE_OWNER_FEATURE);
            let (principal, mut binding) = auth.principal(&authenticating, &hello)?;
            binding.peer_parent = peer_parent;
            let sandbox = sandbox && principal.kind == PrincipalKind::Owner;
            let mut welcome = welcome_with(&authenticating, &principal, requested);
            if matches!(principal.kind, PrincipalKind::Role | PrincipalKind::Cli) {
                welcome.grants = control::grants::welcome(
                    &authenticating,
                    &principal,
                    &binding,
                    Features::requested(&welcome.features),
                );
            }
            Ok((auth, principal, binding, welcome, sandbox, size_owner))
        })
    })
    .await
    .unwrap_or(Err(Fault::ShuttingDown));
    let (auth, principal, binding, mut welcome, sandbox, size_owner) = match negotiated {
        Ok(negotiated) => negotiated,
        Err(fault) => {
            let _ = timeout(HANDSHAKE_WRITE_BOUND, carrier.close(fault)).await;
            return;
        }
    };

    if sandbox {
        welcome.features.push("sandbox".into());
    }
    // Any principal that can attach to a terminal may see who owns its size.
    let size_owner =
        size_owner && matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone);
    if size_owner {
        welcome
            .features
            .push(crate::wire::terminals::SIZE_OWNER_FEATURE.into());
    }
    let features = Features::requested(&welcome.features);
    let (id, wake) = service
        .hub
        .attach_with_features(features.agents, features.accounts);
    if features.account_profile_recovery {
        service.hub.enable_profile_recovery(id);
    }
    if features.account_limit_policy {
        service.hub.enable_account_limit_policy(id);
    }
    if features.start_bound {
        service.hub.enable_start_bound(id);
    }
    if features.window_close {
        service.hub.enable_window_close(id);
    }
    if features.restore_next_check {
        service.hub.enable_restore_next_check(id);
    }
    service.hub.enable_late_waits(id, features.late_waits);
    if let Err(fault) = service.control_roles.connect(&binding, id) {
        service.hub.detach(id);
        let _ = timeout(HANDSHAKE_WRITE_BOUND, carrier.close(fault)).await;
        return;
    }
    if features.control {
        service.hub.enable_control(id);
    }
    if principal.kind == PrincipalKind::Owner {
        service.hub.enable_local_owner(id);
    }
    if features.tasks {
        service.hub.enable_tasks(id);
    }
    if features.owner_pages {
        service.hub.enable_owner_pages(id);
    }
    if features.worktree_cleanup {
        service.hub.enable_worktree_cleanup(id);
    }
    if features.project_branches {
        service.hub.enable_project_branches(id);
    }
    if features.create_project {
        service.hub.enable_create_project(id);
    }
    if size_owner {
        service.hub.enable_size_owner(id);
    }
    let via = match &auth {
        Authentication::Lan => Some(Via::Lan),
        Authentication::Remote(endpoint_id) => Some(Via::Remote(endpoint_id.clone())),
        _ => None,
    };
    let lan = via.is_some();
    let relayed = matches!(via, Some(Via::Remote(_)));
    if let Some(via) = via {
        // A device revoked, or the listener turned off, since the token or endpoint id was
        // checked is refused here; from now on revocation reaches this connection through the
        // hub.
        let registering = service.clone();
        let device = principal.device_id.clone();
        let registered = tokio::task::spawn_blocking(move || {
            registering
                .lan
                .connected(&registering, id, via, device.as_deref())
        })
        .await
        .unwrap_or(Err(Fault::ShuttingDown));
        if let Err(fault) = registered {
            service.hub.detach(id);
            let _ = timeout(HANDSHAKE_WRITE_BOUND, carrier.close(fault)).await;
            return;
        }
    }
    let abort_write = service.hub.write_abort(id);
    let greeting = serde_json::to_string(&welcome).expect("welcome serializes");
    if !matches!(
        timeout(HANDSHAKE_WRITE_BOUND, carrier.send(&greeting)).await,
        Ok(Ok(()))
    ) {
        service.hub.close_replaced_by(id);
        service.control_roles.disconnect(&binding, id);
        service.hub.detach(id);
        if lan {
            let leaving = service.clone();
            let _ =
                tokio::task::spawn_blocking(move || leaving.lan.disconnected(&leaving, id)).await;
        }
        return;
    }
    if relayed {
        // A task of its own: the loop below may wait in a write to a phone that is gone. It does
        // not keep the core from stopping, and once this connection has ended it finds nothing.
        let service = Arc::downgrade(&service);
        tokio::spawn(async move {
            tokio::time::sleep(REPLACED_BOUND).await;
            if let Some(service) = service.upgrade() {
                service.hub.close_replaced_by(id);
            }
        });
    }

    let model_try = features.local_model_try.then(|| {
        service.local_models.tries.connect(id);
        ModelTryGuard {
            service: service.clone(),
            connection: id,
        }
    });
    let (requests, pending) = mpsc::channel(service.limits.max_inflight as usize);
    let dispatcher = tokio::spawn(turns::take(
        service.clone(),
        id,
        principal.clone(),
        binding.clone(),
        pending,
    ));
    let mut session_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(1),
        Duration::from_secs(1),
    );
    session_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if let Some(output) = service.hub.next(id) {
            match output {
                Output::Close(fault) => {
                    let _ = timeout(HANDSHAKE_WRITE_BOUND, carrier.close(fault)).await;
                    break;
                }
                mut output => {
                    let write = async {
                        match &output {
                            Output::Binary { data, .. } => carrier.send_binary(data).await,
                            _ => carrier.send(output.text().expect("text frame")).await,
                        }
                    };
                    // A paused reader may resume while its outbox is within the byte limit.
                    // Once the hub discards a partially written frame, only EOF is safe.
                    let written = tokio::select! {
                        biased;
                        result = write => result.is_ok(),
                        _ = abort_write.notified() => false,
                    };
                    if !written {
                        break;
                    }
                    // Before the next request is read, so the sender of the
                    // one that follows sees what this answer changed.
                    if let Some(commit) = output.take_written()
                        && tokio::task::spawn_blocking(commit).await.is_err()
                    {
                        service_failure(&service, id);
                    }
                    service.hub.finish_write(id, &output);
                }
            }
            continue;
        }

        let received = tokio::select! {
            _ = wake.notified() => continue,
            _ = session_tick.tick(), if principal.session.is_some() => {
                let service_for_check = service.clone();
                let principal = principal.clone();
                let binding = binding.clone();
                let checked = tokio::task::spawn_blocking(move || binding.check_session(&service_for_check, &principal))
                    .await.unwrap_or(Err(Fault::ShuttingDown));
                if let Err(fault) = checked {
                    service.hub.close(id, fault);
                }
                continue;
            }
            value = carrier.receive(service.limits.max_frame_bytes) => value,
        };
        let (message, raw) = match received {
            Receive::Text(text) => match parse(&text) {
                Ok(message) => (message, text),
                Err(fault) => {
                    service.hub.close(id, fault);
                    continue;
                }
            },
            Receive::Fault(fault) => {
                service.hub.close(id, fault);
                continue;
            }
            Receive::End => break,
        };
        match message.get("t").and_then(Value::as_str) {
            Some("ntf") => {
                // Acknowledgement can wait for the terminal's renderer and pump
                // a new window. Keep that work off the shared runtime thread.
                let worker = service.clone();
                let report_binding = binding.generation.clone();
                let role_or_cli =
                    matches!(principal.kind, PrincipalKind::Role | PrincipalKind::Cli);
                let report_allowed =
                    features.agents && local && matches!(principal.via, AuthScheme::Peer);
                if tokio::task::spawn_blocking(move || {
                    worker.notification(
                        id,
                        message,
                        report_allowed,
                        peer_parent,
                        report_binding.as_ref(),
                        role_or_cli,
                    )
                })
                .await
                .is_err()
                {
                    service_failure(&service, id);
                }
            }
            Some("req") => {
                let mut call = match service.decode_call(message, features, sandbox) {
                    Ok(call) => call,
                    Err(fault) => {
                        service.hub.close(id, fault);
                        continue;
                    }
                };
                call.validate_raw_pick_policy(&raw);
                match service.hub.begin_request(id, call.id) {
                    RequestSlot::Tracked => {
                        if requests.try_send(call).is_err() {
                            service.hub.close(id, Fault::SlowConsumer);
                        }
                    }
                    RequestSlot::Duplicate => {
                        service.hub.close(id, Fault::BadFrame("duplicate_id"))
                    }
                    RequestSlot::Full => service.overload(id, &principal, call),
                    RequestSlot::Closed => {}
                }
            }
            _ => service.hub.close(id, Fault::BadFrame("type")),
        }
    }
    // Before this one's terminals pass their size on: a connection that is closing gets none.
    drop(model_try);
    service.hub.close_replaced_by(id);
    service.control_roles.disconnect(&binding, id);
    service.hub.detach(id);
    service.usage.visible.release(id);
    dispatcher.abort();
    if local && features.window_close && principal.kind == PrincipalKind::Owner {
        service.window_close_disconnected(id).await;
    }
    // Detaching terminal streams also shares the renderer and store locks.
    let _ = tokio::task::spawn_blocking(move || {
        service.attachments.disconnect(id);
        service.pty.disconnect(&service, id);
        service.approvals.gone(&service, id);
        if lan {
            service.lan.disconnected(&service, id);
        }
    })
    .await;
}

fn service_failure(service: &Service, id: crate::events::ConnectionId) {
    service.hub.close(id, Fault::ShuttingDown);
}

struct ModelTryGuard {
    service: Arc<Service>,
    connection: crate::events::ConnectionId,
}

impl Drop for ModelTryGuard {
    fn drop(&mut self) {
        self.service.local_models.tries.disconnect(self.connection);
    }
}

fn parse(text: &str) -> Result<Value, Fault> {
    serde_json::from_str(text).map_err(|_| Fault::BadFrame("syntax"))
}

#[cfg(test)]
mod limit_policy_grant_tests {
    use super::*;

    #[test]
    fn paired_phone_advertises_limit_policy_only_when_negotiated() {
        use crate::accounts::limit_policy::{GET, SET};

        let phone = Principal {
            kind: PrincipalKind::Phone,
            ..owner_principal(AuthScheme::PhoneSession)
        };
        let operations = |account_limit_policy| {
            grants(
                &phone,
                Features {
                    accounts: true,
                    account_limit_policy,
                    ..Features::default()
                },
            )
            .remove(0)
            .ops
        };
        let old = operations(false);
        assert!(old.iter().any(|op| op == "account.list"));
        assert!(!old.iter().any(|op| op == GET || op == SET));
        let current = operations(true);
        assert!(current.iter().any(|op| op == GET));
        assert!(current.iter().any(|op| op == SET));
    }
}
