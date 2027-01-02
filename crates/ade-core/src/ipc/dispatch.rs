//! Request handling after the wire decoder has established the request shape.

pub(crate) mod attachments;
pub(crate) mod owner_pages;
mod pick_calls;
#[cfg(test)]
mod profile_visibility_tests;
pub(crate) mod refused_starts;
pub(crate) use pick_calls::recover_policy;

mod codex_setup;
pub(crate) mod project_memory;
mod settings_calls;
mod task_calls;

use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use ade_platform::{Autostart, IfCoreRunning, PlatformError};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Fault, Features,
    control::{callers::Binding, grants},
    error, internal, not_found, object, receipts,
    turns::{Turn, WORD_WAIT},
};
use crate::{
    accounts::gate::Gates,
    control::{approvals, consent, sessions},
    events::{ConnectionId, Written, response_failure},
    git,
    pty::{AnswerWait, InputCompletion, TerminalWait},
    store::{OperationLookup, Store, WRITE_RETRY_WINDOW, store_attempt},
    supervisor::{Service, now, snapshot},
    wire::{
        DecodeError, JsonObject,
        accounts::{ClientIconsResult, ResolveArgs},
        agents::{
            AccountClient, AdapterVerification, DialogueUnavailable, REPORT_OP, RoleListResult,
        },
        common::{CoreState, Error, ErrorCode, Principal, PrincipalKind, Seq, Topic},
        control::ControlSet,
        envelope::{Failure, Success},
        events::CoreData,
        requests::Request,
        search::SkipReason,
        session::{
            AutostartState, AutostartStatus, OperationGetResult, ReloadEnvironmentResult,
            StatusResult, SubscribeArgs, SubscriptionSnapshot, UnsubscribeResult,
        },
        settings::SettingsListResult,
        terminals::InputResult,
    },
};

fn held_store_refusal() -> Error<ErrorCode> {
    error(
        ErrorCode::StoreUnavailable,
        "Another program holds the store",
        true,
        json!({"state": crate::wire::common::StoreState::Locked}),
    )
}

/// The requests without an `op_id` that the core tries again beside a held store. Each writes at
/// most once, in one transaction, and shows nothing before it. A request joins this list only when
/// all it does has been read, and
/// `each_switch_beside_a_held_store_is_set_once_it_is_free_and_untouched_after_a_no` has it.
fn writes_once(request: &Request) -> bool {
    matches!(
        request,
        Request::AccountSetDefault(_)
            | Request::ControlOverageSet(_)
            | Request::ProjectSetAgentMode(_)
            | Request::RoleApplyPermissionDefault(_)
            | Request::RoleKeep(_)
            | Request::RoleRecoverySet(_)
            | Request::RoleSetControl(_)
            | Request::RoleSetProfile(_)
            | Request::RoleSetSandbox(_)
            | Request::TaskPolicySet(_)
            | Request::WorktreePin(_)
    )
}

struct DialogueTarget {
    terminal_generation: u64,
    role: Option<(crate::claude::Generation, bool)>,
}

/// The identity available to the dispatcher after authentication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Owner,
    Role {
        role_id: String,
        terminal_id: String,
        generation: u64,
        seat: ControlSet,
    },
    Cli {
        project_id: Option<String>,
        seat: Option<ControlSet>,
        session: Option<String>,
    },
}

impl Caller {
    pub(crate) fn seat(&self) -> Option<ControlSet> {
        match self {
            Self::Owner => None,
            Self::Role { seat, .. } => Some(*seat),
            Self::Cli { seat, .. } => *seat,
        }
    }
}

pub(super) struct Call {
    pub(super) id: u32,
    trace: CallTrace,
    args: JsonObject,
    accounts: bool,
    agents: bool,
    create_project: bool,
    control: bool,
    tasks: bool,
    decoded: Result<Request, DecodeError>,
    features: Features,
    /// Since when the store, held by another program, has refused this request.
    refused_since: Option<Instant>,
    /// The store has refused this very request, not only a press before it.
    tried: bool,
    /// A word to an agent stood behind an earlier press on it.
    stood_behind: bool,
    /// The Stop all barrier of the word's resolved project, separate from mutation keys.
    word_project_stop: Option<String>,
}

pub(super) fn project_stop_key(project: &str) -> String {
    format!("project-stop:{project}")
}

struct CallTrace {
    op: String,
    op_id: Option<String>,
    received_at: Instant,
    caller: &'static str,
    known_op: bool,
    hook_status: bool,
    /// The event number that the answer carries where its rows were read beside the store's lock.
    read_at: Option<Seq>,
}

enum Execution {
    Reply(JsonObject),
    Replied,
    Input(InputCompletion),
    Answer(AnswerWait),
    TerminalWait(TerminalWait),
    ApprovalWait(approvals::Wait),
    EventWait(crate::tasks::wait::EventWait),
}

#[derive(Default)]
struct ReplyEffects {
    written: Option<Written>,
    closed_tasks: Vec<crate::wire::tasks::TaskSummary>,
    closing_ci_read: Option<crate::tasks::ci_receipts::ClosingRead>,
    return_stop: bool,
    read_at: Option<Seq>,
}

impl Call {
    pub(super) fn validate_raw_pick_policy(&mut self, frame: &str) {
        if matches!(self.decoded, Ok(Request::PickPolicyReplace(_)))
            && let Err((pointer, reason)) = pick_calls::check_raw_policy(frame)
        {
            self.decoded = Err(DecodeError::InvalidPickPolicy {
                id: self.id,
                pointer,
                reason,
            });
        }
    }

    /// Whether the request goes ahead of a press on the same object that is being tried again: what
    /// a person types or answers to an agent, and the operations of class `read`.
    pub(super) fn passes_a_held_press(&self) -> bool {
        let op = self.trace.op.as_str();
        matches!(
            op.rsplit('.').next(),
            Some("get" | "history" | "list" | "read" | "show" | "status")
        ) || matches!(
            op,
            "account.client_icons"
                | "account.detect"
                | "account.model_options"
                | "account.own_skills.preview"
                | "account.probe_home"
                | "account.resolve"
                | "agent.answer"
                | "agent.client_prompts"
                | "agent.handover_pack"
                | "agent.question"
                | "agent.usage"
                | "control.approval.decide"
                | "control.approval.wait"
                | "control.context"
                | "core.autostart"
                | "events.subscribe"
                | "events.unsubscribe"
                | "merge.check"
                | "project.branches"
                | "project.ci"
                | "project.memory_preview"
                | "project.plan"
                | "search.query"
                | "sprint.preview"
                | "task.diff"
                | "task.events"
                | "task.report"
                | "terminal.attach"
                | "terminal.detach"
                | "terminal.file"
                | "terminal.input"
                | "terminal.resize"
                | "terminal.signal"
                | "terminal.wait"
                | "usage.limits"
                | "usage.models"
                | "usage.spend"
                | "worktree.changes"
                | "worktree.cleanup.log"
                | "worktree.cleanup.plan"
                | "worktree.commits"
        )
    }

    /// Whether the request tells an agent something: the person's answer to its question, or their
    /// yes or no to what it asked for.
    pub(super) fn is_a_word_to_an_agent(&self) -> bool {
        matches!(
            self.decoded,
            Ok(Request::AgentAnswer(_) | Request::ControlApprovalDecide(_))
        )
    }

    pub(super) fn ends_an_agent(&self) -> bool {
        matches!(
            self.decoded,
            Ok(Request::AgentStop(_) | Request::TerminalClose(_))
        )
    }

    pub(super) fn project_of_stop_all(&self) -> Option<&str> {
        match &self.decoded {
            Ok(Request::ProjectAgentsStopAll(call)) => Some(&call.args.project_id),
            _ => None,
        }
    }

    pub(super) fn word_targets_press(&self, names: &[String], object: &str) -> bool {
        self.word_project_stop.as_deref() == Some(object) || names.iter().any(|name| name == object)
    }

    /// What the request changes, as far as its arguments name it: a role before its project. A
    /// request that names nothing stands for its operation, and so does the choice of a default
    /// account: it names the account chosen, and changes which one is the default.
    pub(super) fn object(&self) -> String {
        if matches!(self.decoded, Ok(Request::AccountSetDefault(_))) {
            return self.trace.op.clone();
        }
        self.named_object().unwrap_or_else(|| self.trace.op.clone())
    }

    fn named_object(&self) -> Option<String> {
        let named = |name: &str| self.args.get(name).and_then(Value::as_str);
        let role = |name: &str| self.args.get("role")?.get(name)?.as_str();
        if let Some(id) = named("role_id").or_else(|| role("id")) {
            return Some(id.into());
        }
        if let (Some(project), Some(key)) = (named("project_id"), role("key")) {
            return Some(format!("{project} {key}"));
        }
        [
            "terminal_id",
            "worktree_id",
            "task_id",
            "account_id",
            "project_id",
        ]
        .into_iter()
        .find_map(named)
        .map(str::to_owned)
    }

    /// The request stood behind a press that the store refused, so it has been waiting for the same
    /// program since it came.
    pub(super) fn behind_a_held_press(mut self) -> Self {
        self.refused_since.get_or_insert(self.trace.received_at);
        self
    }

    pub(super) fn received_at(&self) -> Instant {
        self.trace.received_at
    }

    #[cfg(test)]
    pub(super) fn came(mut self, ago: std::time::Duration) -> Self {
        self.trace.received_at -= ago;
        self
    }

    /// The held store refused this request itself.
    pub(super) fn refused(mut self) -> Self {
        self.tried = true;
        self
    }

    pub(super) fn was_tried(&self) -> bool {
        self.tried
    }

    /// The word stands behind an earlier press on its agent, so its time counts until it is sent on.
    pub(super) fn behind_a_press(mut self) -> Self {
        self.stood_behind = true;
        self
    }

    pub(super) fn stood_behind(&self) -> bool {
        self.stood_behind
    }

    pub(super) fn turn(&self) -> Turn {
        if !self.may_wait_on_platform() {
            Turn::InOrder
        } else if self.decoded.as_ref().is_ok_and(writes_once) {
            Turn::Switch
        } else {
            // Independent repository turns share the connection's in-flight limit.
            Turn::Beside
        }
    }

    fn may_wait_on_platform(&self) -> bool {
        if let Ok(Request::ProposalSubmit(call)) = &self.decoded {
            return !call.args.media.is_empty();
        }
        matches!(
            self.decoded,
            Ok(Request::CoreReloadEnvironment(_)
                | Request::SpeechDelete(_)
                | Request::CoreAutostart(_)
                | Request::CoreSetAutostart(_)
                | Request::AccountDetect(_)
                | Request::AccountProbeHome(_)
                | Request::AccountResolve(_)
                | Request::AccountModelOptions(_)
                | Request::AccountPlanPreview(_)
                | Request::AccountModelOptionsRefresh(_)
                | Request::AccountCreate(_)
                | Request::AccountKeyAdd(_)
                | Request::AccountKeyCheck(_)
                | Request::AccountKeyReplace(_)
                | Request::AccountKeyRemove(_)
                | Request::AccountKeyCleanup(_)
                | Request::AccountRemove(_)
                | Request::AccountProfileReview(_)
                | Request::AccountProfileConfirm(_)
                | Request::AccountProfileCancel(_)
                | Request::AccountRegister(_)
                | Request::AccountImportPreview(_)
                | Request::AccountImportConfirm(_)
                | Request::AccountOwnSkillsGet(_)
                | Request::AccountOwnSkillsPreview(_)
                | Request::AccountOwnSkillsSet(_)
                | Request::OwnerPagesImportPreview(_)
                | Request::OwnerPagesImportConfirm(_)
                | Request::AccountUpdate(_)
                | Request::AccountGeneratorGet(_)
                | Request::AccountGeneratorPreview(_)
                | Request::AccountGeneratorLayer(_)
                | Request::AccountCheckSignIn(_)
                | Request::AccountPaceSet(_)
                | Request::AccountReadLimits(_)
                | Request::AccountSignIn(_)
                | Request::AccountInstall(_)
                | Request::AccountMove(_)
                | Request::AccountProjectionApply(_)
                | Request::AccountProjectionRollback(_)
                | Request::AccountProjectionResolve(_)
                | Request::CoreSetProjectsRoot(_)
                | Request::MeetingGet(_)
                | Request::MeetingEdit(_)
                | Request::CorePrepareWindowClose(_)
                | Request::CoreCancelWindowClose(_)
                | Request::CoreSetFolderTrust(_)
                | Request::SettingsGet(_)
                | Request::SettingsSet(_)
                | Request::SettingsReset(_)
                | Request::PickPolicyGet(_)
                | Request::PickPolicyReplace(_)
                | Request::PickHoldSet(_)
                | Request::PickExceptionRecord(_)
                | Request::WorktreeList(_)
                | Request::WorktreeCreate(_)
                | Request::WorktreeRemove(_)
                | Request::WorktreePin(_)
                | Request::WorktreeCleanupPlan(_)
                | Request::WorktreeCleanupLog(_)
                | Request::WorktreeChanges(_)
                | Request::WorktreeCommits(_)
                | Request::ProjectMemoryPreview(_)
                | Request::ProjectMemoryConfirm(_)
                | Request::ProjectBranches(_)
                | Request::ProjectBranchPrepare(_)
                | Request::TerminalFile(_)
                | Request::EventWait(_)
                | Request::TaskList(_)
                | Request::TaskGet(_)
                | Request::TaskDiff(_)
                | Request::TaskDispatch(_)
                | Request::MergeCheck(_)
                | Request::MergeRecord(_)
                | Request::ReviewSubmit(_)
                | Request::ReviewResolve(_)
                | Request::ReviewVerifyFix(_)
                | Request::ReviewAllowSameMaker(_)
                | Request::TaskPolicySet(_)
                | Request::TaskPolicyGet(_)
                | Request::StrictnessGet(_)
                | Request::StrictnessSet(_)
                | Request::TaskCreate(_)
                | Request::ProjectRegister(_)
                | Request::ProjectRemove(_)
                | Request::ProjectSetAgentMode(_)
                | Request::RoleSetSandbox(_)
                | Request::RoleSetProfile(_)
                | Request::RoleApplyPermissionDefault(_)
                | Request::AgentClientPrompts(_)
                | Request::AgentLocalModels(_)
                | Request::RoleSetControl(_)
                | Request::RoleRecoverySet(_)
                | Request::RoleKeep(_)
                | Request::RoleReap(_)
                | Request::ProjectPlan(_)
                | Request::ProjectCreate(_)
                | Request::ProjectCreateChooseAccount(_)
                | Request::ProjectCreateCancel(_)
                | Request::ProjectCreationDismiss(_)
                | Request::SandboxCreate(_)
                | Request::SandboxRemove(_)
                | Request::AgentHandoverPack(_)
                | Request::AgentHandoverConfirm(_)
                | Request::AgentStart(_)
                | Request::CodexTaskSetup(_)
                | Request::CodexTaskStartAction(_)
                | Request::DialogueTurn(_)
                | Request::AgentGoOn(_)
                | Request::AgentRelaunch(_)
                | Request::AgentStop(_)
                | Request::RoleRemove(_)
                | Request::ProjectRunStart(_)
                | Request::ProjectRunStop(_)
                | Request::ProjectAgentsStopAll(_)
                | Request::ProjectAgentsStartAll(_)
                | Request::TerminalCreate(_)
                | Request::TerminalRespawn(_)
                | Request::NotificationsConfigure(_)
                | Request::LocalModelsAction(_)
                | Request::SearchQuery(_)
                | Request::NotificationsDisconnectTelegram(_)
                | Request::TerminalClose(_))
        )
    }
}

impl Service {
    pub(crate) fn subscribe_at_core_cut(
        &self,
        connection: ConnectionId,
        id: u32,
        args: &SubscribeArgs,
        snapshot: impl FnOnce(&CoreData) -> Option<SubscriptionSnapshot>,
    ) -> Result<(), Fault> {
        // Core state changes take the same guard through publication.
        self.with_core_state(|state| {
            self.hub
                .subscribe(connection, id, args.clone(), snapshot(state))
        })
    }

    pub(super) fn decode_call(
        &self,
        message: Value,
        features: Features,
        sandbox: bool,
    ) -> Result<Call, Fault> {
        let Features {
            agents,
            accounts,
            create_project,
            usage,
            control,
            tasks,
            ..
        } = features;
        let received_at = Instant::now();
        let fields = message.as_object().ok_or(Fault::BadFrame("syntax"))?;
        let id = fields
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let op = fields.get("op").and_then(Value::as_str).map(str::to_owned);
        let (Some(id), Some(op)) = (id, op) else {
            return Err(Fault::BadFrame("syntax"));
        };
        let op_id = fields
            .get("op_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let account_keys = crate::wire::account_keys::accepts_key(&op);
        let args =
            fields
                .get("args")
                .and_then(Value::as_object)
                .map_or_else(Default::default, |args| {
                    if account_keys {
                        crate::wire::account_keys::public_arguments(&op, args)
                    } else {
                        args.clone()
                    }
                });
        let decoded = if (op == crate::wire::accounts::MODEL_CATALOG_REFRESH
            && !features.account_model_catalog)
            || (crate::wire::accounts::PROFILE_RECOVERY_OPS.contains(&op.as_str())
                && !features.account_profile_recovery)
            || (crate::wire::accounts::PLAN_OPS.contains(&op.as_str()) && !features.account_plan)
            || (matches!(
                op.as_str(),
                crate::accounts::limit_policy::GET | crate::accounts::limit_policy::SET
            ) && !features.account_limit_policy)
            || (op == crate::wire::tasks::DIFF_OP && !features.task_diff)
            || (op == crate::wire::tasks::NOT_DONE_OP && !features.not_done)
            || (crate::wire::strictness::OPS.contains(&op.as_str()) && !features.strictness)
            || (crate::wire::worktrees::CLEANUP_OPS.contains(&op.as_str())
                && !features.worktree_cleanup)
            || (op == crate::wire::worktrees::CHANGES_OP && !features.worktree_changes)
            || (op == crate::wire::worktrees::COMMITS_OP && !features.worktree_commits)
            || (matches!(
                op.as_str(),
                crate::wire::projects::BRANCHES_READ | crate::wire::projects::BRANCH_PREPARE
            ) && !features.project_branches)
            || (crate::wire::projects::MEMORY_OPS.contains(&op.as_str())
                && !features.project_memory)
            || (op == crate::wire::terminals::FILE_OP && !features.terminal_files)
            || (crate::wire::agents::ANSWER_OPS.contains(&op.as_str()) && !features.agent_answer)
            || (op == crate::wire::agents::GO_ON_OP && !features.letters_held)
        {
            Err(DecodeError::UnknownOp { id, op: op.clone() })
        } else {
            self.decoder
                .requests
                .decode_with_extensions(
                    message,
                    agents,
                    accounts,
                    create_project,
                    usage,
                    (control, tasks),
                )
                .and_then(|request| {
                    if let Request::MailSend(send) = &request
                        && !features.task_diff
                        && send.args.expected_task.is_some()
                    {
                        return Err(DecodeError::InvalidArgument {
                            id,
                            pointer: "/args/expected_task".into(),
                        });
                    }
                    if !features.project_memory
                        && match &request {
                            Request::ProjectPlan(call) => matches!(
                                &call.args,
                                crate::wire::projects::PlanArgs::New { args } if args.set_up_memory
                            ),
                            Request::ProjectCreate(call) => matches!(
                                &call.args,
                                crate::wire::projects::CreateRequestArgs::New { args, .. }
                                    if args.set_up_memory
                            ),
                            _ => false,
                        }
                    {
                        return Err(DecodeError::InvalidArgument {
                            id,
                            pointer: "/args/args/set_up_memory".into(),
                        });
                    }
                    if !features.not_done
                        && match &request {
                            Request::TaskReturn(call) => call.args.not_done.is_some(),
                            Request::TaskList(call) => call.args.not_done.is_some(),
                            _ => false,
                        }
                    {
                        return Err(DecodeError::InvalidArgument {
                            id,
                            pointer: "/args/not_done".into(),
                        });
                    }
                    if !features.wait_end
                        && matches!(&request,
                            Request::EventWait(call) if call.args.ends_in_ms.is_some())
                    {
                        return Err(DecodeError::InvalidArgument {
                            id,
                            pointer: "/args/ends_in_ms".into(),
                        });
                    }
                    if !features.strictness
                        && match &request {
                            Request::TaskCreate(call) => call.args.target.is_some(),
                            Request::TaskUpdate(call) => call.args.target.is_some(),
                            _ => false,
                        }
                    {
                        return Err(DecodeError::InvalidArgument {
                            id,
                            pointer: "/args/target".into(),
                        });
                    }
                    if !sandbox
                        && matches!(
                            request,
                            Request::SandboxCreate(_) | Request::SandboxRemove(_)
                        )
                    {
                        return Err(DecodeError::UnknownOp { id, op: op.clone() });
                    }
                    if let Request::AccountModelOptions(call) = &request
                        && call.args.passive.is_some()
                        && (!features.account_model_catalog_passive
                            || call.args.client != AccountClient::Codex)
                    {
                        return Err(DecodeError::InvalidArgument {
                            id,
                            pointer: "/args/passive".into(),
                        });
                    }
                    if let Request::EventsSubscribe(call) = &request
                        && let Some(index) = call.args.topics.iter().position(|topic| {
                            (*topic == Topic::Roles && !agents)
                                || (*topic == Topic::Accounts && !accounts)
                                || (*topic == Topic::Usage && !usage)
                                || (*topic == Topic::Control && !control)
                                || (*topic == Topic::Tasks && !tasks)
                                || (*topic == Topic::OwnerPages
                                    && (!features.owner_pages || call.args.project_id.is_none()))
                        })
                    {
                        return Err(DecodeError::InvalidArgument {
                            id,
                            pointer: format!("/args/topics/{index}"),
                        });
                    }
                    Ok(request)
                })
        };
        if matches!(decoded, Err(DecodeError::BadFrame)) {
            return Err(Fault::BadFrame("syntax"));
        }
        Ok(Call {
            id,
            trace: CallTrace {
                known_op: !matches!(decoded, Err(DecodeError::UnknownOp { .. })),
                op,
                op_id,
                received_at,
                caller: "outside",
                hook_status: false,
                read_at: None,
            },
            args,
            accounts,
            agents,
            create_project,
            control,
            tasks,
            decoded,
            features,
            refused_since: None,
            tried: false,
            stood_behind: false,
            word_project_stop: None,
        })
    }

    /// How requests name what this one is about: an agent by its role and by its terminal, and a yes
    /// or no is about the agent that asked. Waits for the store.
    pub(super) fn names_of(&self, call: &mut Call) -> Vec<String> {
        let named = |name: &str| call.args.get(name).and_then(Value::as_str);
        #[cfg(test)]
        if let Some(approval) = named("approval_id") {
            crate::pty::tests_hook::passes("the look for the agent of an approval", approval);
        }
        let asker = named("approval_id").and_then(|id| self.approvals.asker(id));
        // The operation's name would make one agent of all whose approvals are decided.
        let word = call.is_a_word_to_an_agent();
        let object = if word {
            call.named_object()
        } else {
            Some(call.object())
        };
        let mut names = Vec::from_iter(object);
        let Some(store) = self.store_handle() else {
            return names;
        };
        let store = store.lock().expect("store poisoned");
        let named_role = asker.or_else(|| named("role_id").map(str::to_owned));
        let by_role = named_role.is_some();
        let role = named_role
            .or_else(|| named("terminal_id").and_then(|id| store.role_id(id).ok().flatten()));
        if let Some(role) = role {
            if (by_role || word)
                && let Ok(Some(target)) = store.role(&role)
            {
                if by_role {
                    names.extend(target.terminal_id);
                }
                if word {
                    call.word_project_stop = Some(project_stop_key(&target.project_id));
                }
            }
            names.push(role);
        }
        names
    }

    /// Whether the request was refused before anything of it took place, so that the core may run
    /// it again from its start. With an `op_id`, nothing has: no side effect stands before the
    /// admission (core-ipc 2.8), and the store has none.
    fn took_nothing(
        &self,
        call: &Call,
        request: &Request,
        executed: &Result<Execution, Error<ErrorCode>>,
    ) -> bool {
        let Err(refusal) = executed else {
            return false;
        };
        if refusal.admitted
            || !matches!(
                refusal.code,
                ErrorCode::Internal | ErrorCode::StoreUnavailable
            )
        {
            return false;
        }
        let Some(op_id) = &call.trace.op_id else {
            return writes_once(request);
        };
        // Closing the window has a turn and waits of its own.
        if matches!(request, Request::CorePrepareWindowClose(_)) {
            return false;
        }
        let (Ok(op_id), Some(store)) = (Uuid::parse_str(op_id), self.store_handle()) else {
            return false;
        };
        let found = store
            .lock()
            .expect("store poisoned")
            .operation(op_id, now());
        matches!(found, Ok(OperationLookup::Missing))
    }

    /// Answers the request, or gives it back when another program's lock on the store refused it
    /// and it is to be tried again (`turns`). Between two tries it holds nothing.
    pub(super) fn dispatch(
        self: &Arc<Self>,
        connection: ConnectionId,
        principal: &Principal,
        binding: &Binding,
        mut call: Call,
    ) -> Option<Call> {
        let id = call.id;
        call.trace.caller = log_caller(principal);
        if call.was_tried()
            && call
                .refused_since
                .is_some_and(|since| since.elapsed() >= WRITE_RETRY_WINDOW)
        {
            self.finish_call(connection, id, call.trace, Err(held_store_refusal()));
            return None;
        }
        if principal.kind == PrincipalKind::Role
            && principal.via == crate::wire::common::AuthScheme::Peer
        {
            let refusal = grants::denied(principal.set, &call.trace.op, "capability_required");
            // The hook forwarder uses the core.status reply to confirm its report was processed.
            let result = match &call.decoded {
                Ok(Request::AccountPaceSet(_)) => {
                    Err(grants::denied(principal.set, &call.trace.op, "owner_only"))
                }
                Ok(Request::AdapterCompactionContext(request)) if call.control => {
                    if binding.admits_generation(&request.args.terminal_id, request.args.generation)
                    {
                        self.pty.compaction_context(self, &request.args).map(object)
                    } else {
                        Err(grants::denied(
                            principal.set,
                            &call.trace.op,
                            "outside_scope",
                        ))
                    }
                }
                Ok(Request::AdapterPromptContext(request)) if call.agents => {
                    let args = &request.args;
                    let admitted = binding.admits_generation(&args.terminal_id, args.generation);
                    let context = if admitted {
                        let knows_step = call.features.strictness;
                        self.pty
                            .prompt_context(self, args, binding.peer_parent, knows_step)
                    } else {
                        Default::default()
                    };
                    let text = admitted
                        .then(|| self.pty.begin_request(self, args))
                        .flatten();
                    let (step, delivery) = context.step.unzip();
                    let result = object(crate::wire::agents::PromptContextResult {
                        phone: context.phone,
                        step,
                        text,
                    });
                    if let Some(delivery) = delivery {
                        let written = Some(delivery.after_write(self));
                        self.finish_answer(connection, id, call.trace, result, written);
                        return None;
                    }
                    Ok(result)
                }
                Ok(Request::AdapterStopContext(request)) if call.agents => {
                    let args = &request.args;
                    if !binding.admits_generation(&args.terminal_id, args.generation) {
                        let result = object(crate::wire::agents::StopContextResult { text: None });
                        self.finish_call(connection, id, call.trace, Ok(Some(result)));
                        return None;
                    }
                    let received = now();
                    let listens = principal
                        .set
                        .is_some_and(crate::agents::open_wait::hears_mail);
                    let look = listens && args.prompt_id.is_some();
                    let pending = principal
                        .role_id
                        .as_deref()
                        .filter(|_| listens)
                        .map_or_else(Vec::new, |role| {
                            self.mail
                                .claims
                                .pending(role, &args.terminal_id, args.generation)
                        });
                    if look || !pending.is_empty() {
                        let (service, args, trace) = (self.clone(), args.clone(), call.trace);
                        tokio::spawn(async move {
                            let text = crate::pty::Manager::stop_request_after_wait(
                                &service, args, received, look, pending,
                            )
                            .await;
                            let result = object(crate::wire::agents::StopContextResult { text });
                            service.finish_call(connection, id, trace, Ok(Some(result)));
                        });
                        return None;
                    }
                    let text = self.pty.stop_request_of(self, args, received);
                    Ok(object(crate::wire::agents::StopContextResult { text }))
                }
                Ok(Request::CoreStatus(_)) => {
                    call.trace.hook_status = true;
                    Err(refusal)
                }
                decoded => {
                    if let (Ok(_), Some((terminal, generation))) = (decoded, &binding.generation) {
                        let reason = Err(refusal_reason(&refusal));
                        self.note_request((terminal, *generation), &call.trace, false, reason);
                    }
                    self.trace_control_refusal(principal, &call.trace.op, Err(refusal))
                }
            };
            self.finish_call(connection, id, call.trace, result.map(Some));
            return None;
        }
        if matches!(
            call.trace.op.as_str(),
            crate::wire::control::COMPACTION_OP
                | crate::wire::agents::PROMPT_CONTEXT_OP
                | crate::wire::agents::STOP_CONTEXT_OP
        ) {
            let refusal = grants::denied(principal.set, &call.trace.op, "capability_required");
            self.finish_call(connection, id, call.trace, Err(refusal));
            return None;
        }
        let request = match &call.decoded {
            Ok(request) => request,
            Err(cause) => {
                if let Some(response) = cause.clone().response(0) {
                    let code = Some(response.error.code);
                    let too_large = self
                        .hub
                        .respond(connection, id, |ev| Failure::new(id, ev, response.error));
                    call.trace.emit(self, id, code, None, too_large);
                } else {
                    self.hub.close(connection, Fault::BadFrame("syntax"));
                }
                return None;
            }
        };
        let caller = match binding.caller(self, principal) {
            Ok(caller) => caller,
            Err(fault) => {
                self.hub.close(connection, fault);
                return None;
            }
        };
        let mut principal = principal.clone();
        principal.set = caller.seat();
        let window_turn = matches!(
            request,
            Request::CorePrepareWindowClose(_) | Request::CoreCancelWindowClose(_)
        ) && matches!(caller, Caller::Owner)
            && principal.kind == PrincipalKind::Owner
            && principal.via == crate::wire::common::AuthScheme::Peer
            && call.features.window_close;
        let (turn, active) = if window_turn {
            let turn = tokio::runtime::Handle::current().block_on(self.window_close_turn());
            (Some(turn), None)
        } else {
            let Ok(guard) = self.active_requests.clone().try_read_owned() else {
                self.finish_call(
                    connection,
                    id,
                    call.trace,
                    Err(Fault::ShuttingDown.into_error()),
                );
                return None;
            };
            (None, Some(guard))
        };
        let mut effects = ReplyEffects::default();
        let (mut executed, attempt) = store_attempt(|| {
            self.execute(
                connection,
                &principal,
                &caller,
                &call,
                request,
                &mut effects,
            )
        });
        call.trace.read_at = effects.read_at;
        if attempt.held && !attempt.committed && self.took_nothing(&call, request, &executed) {
            let since = *call.refused_since.get_or_insert_with(Instant::now);
            if since.elapsed() < WRITE_RETRY_WINDOW {
                self.trace("request.store_held");
                return Some(call.refused());
            }
            executed = Err(held_store_refusal());
        }
        // A close's turn ends here, before its answer goes out: the owner's next request runs
        // beside this one and has to find the turn over.
        let mut active = active.or_else(|| turn.and_then(|turn| turn.done()));
        if let Caller::Role {
            terminal_id,
            generation,
            ..
        } = &caller
        {
            let answer = executed.as_ref().map(|_| ()).map_err(refusal_reason);
            let listens = matches!(&executed, Ok(Execution::EventWait(wait)) if wait.listens());
            self.note_request((terminal_id, *generation), &call.trace, listens, answer);
        }
        if let Err(error) = &executed
            && error.code == ErrorCode::ApprovalRequired
            && let Some(approval) = error.details.get("approval_id").and_then(Value::as_str)
        {
            self.approvals.listens(self, approval, connection);
        }
        let result = match executed {
            Ok(Execution::Input(completion)) => {
                // Enqueue in request order on the sequential lane. The PTY
                // writer settles the request without holding up that lane.
                let service = self.clone();
                let trace = call.trace;
                tokio::spawn(async move {
                    let _active = active;
                    let result = completion.await.unwrap_or_else(|_| Err(internal()));
                    service.finish_call(
                        connection,
                        id,
                        trace,
                        result.map(|written| Some(object(InputResult { written }))),
                    );
                });
                return None;
            }
            Ok(Execution::Answer(wait)) => {
                let service = self.clone();
                let trace = call.trace;
                tokio::spawn(async move {
                    let _active = active;
                    let result = wait.finish().await;
                    service.finish_call(
                        connection,
                        id,
                        trace,
                        result.map(|result| Some(object(result))),
                    );
                });
                return None;
            }
            Ok(Execution::TerminalWait(wait)) => {
                let service = self.clone();
                let trace = call.trace;
                tokio::spawn(async move {
                    // Keep the drain guard until ordered shutdown's response is queued.
                    let _active = active;
                    let result = wait.finish(connection).await;
                    service.finish_call(
                        connection,
                        id,
                        trace,
                        result.map(|result| Some(object(result))),
                    );
                });
                return None;
            }
            Ok(Execution::ApprovalWait(wait)) => {
                let service = self.clone();
                let trace = call.trace;
                tokio::spawn(async move {
                    let _active = active;
                    let result = wait.finish(connection).await;
                    service.finish_call(
                        connection,
                        id,
                        trace,
                        result.map(|result| Some(object(result))),
                    );
                });
                return None;
            }
            Ok(Execution::EventWait(wait)) => {
                self.await_event(connection, id, call.trace, wait, call.features.owner_pages);
                // A wait holds no request guard (tasks.md 4.2): the ordered
                // stop answers it itself and never drains it.
                return None;
            }
            Ok(Execution::Reply(mut result)) => {
                if let Some(read) = effects.closing_ci_read.take() {
                    drop(active.take());
                    read.wait();
                }
                if !call.features.owner_pages && call.trace.op.starts_with("mail.") {
                    if let Some(message) = result.get_mut("message").and_then(Value::as_object_mut)
                    {
                        message.remove("proposal_verdict");
                    }
                    if let Some(messages) = result.get_mut("messages").and_then(Value::as_array_mut)
                    {
                        for message in messages.iter_mut().filter_map(Value::as_object_mut) {
                            message.remove("proposal_verdict");
                        }
                    }
                }
                if !call.control {
                    crate::wire::control::strip_result(&mut result);
                } else if principal.kind != PrincipalKind::Owner {
                    crate::wire::control::strip_compaction_paths(&mut result);
                }
                if !call.accounts {
                    crate::wire::accounts::strip_terminal_bindings(&mut result);
                }
                if !call.features.late_waits.refused_starts {
                    refused_starts::strip_result(&mut result);
                }
                let kinds = (
                    call.features.account_limit_policy,
                    call.features.start_bound,
                );
                if kinds != (true, true) {
                    crate::wire::accounts::for_page(&mut result, kinds.0, kinds.1);
                }
                if !call.features.worktree_cleanup {
                    crate::wire::worktrees::strip_pins(&mut result);
                }
                if !call.agents
                    && let Some(terminal) =
                        result.get_mut("terminal").and_then(Value::as_object_mut)
                {
                    terminal.remove("agent");
                }
                Ok(Some(result))
            }
            Ok(Execution::Replied) => Ok(None),
            Err(mut error) => {
                if !call.features.worktree_cleanup {
                    crate::wire::worktrees::hide_kept(
                        &mut error,
                        ErrorCode::WorktreeKept,
                        ErrorCode::WorktreeLocked,
                    );
                }
                Err(error)
            }
        };
        let outcome = match &result {
            Ok(Some(answer)) => {
                let held = call.features.letters_held;
                crate::tasks::outcome::Outcome::of(self, request, answer, held)
            }
            _ => None,
        };
        let result = match (outcome, result) {
            (Some(outcome), Ok(Some(answer))) => {
                let service = self.clone();
                let trace = call.trace;
                tokio::spawn(async move {
                    let _active = active;
                    let answer = outcome.finish(answer).await;
                    service.finish_call(connection, id, trace, Ok(Some(answer)));
                });
                return None;
            }
            (_, result) => result,
        };
        if effects.return_stop && matches!(result, Ok(Some(_))) {
            let (written, response) = tokio::sync::oneshot::channel();
            effects.written = Some(Box::new(move || {
                let _ = written.send(());
            }));
            // A disconnected caller drops the callback. The return is still committed.
            let service = self.clone();
            let actor = caller.clone();
            tokio::spawn(async move {
                let _ = response.await;
                let _ = tokio::task::spawn_blocking(move || {
                    service.pty.arm_return_stop(&service, &actor)
                })
                .await;
            });
        }
        match (result, effects.written) {
            (Ok(Some(result)), Some(written)) => {
                self.finish_answer(connection, id, call.trace, result, Some(written));
            }
            (result, _) => self.finish_call(connection, id, call.trace, result),
        }
        self.spawn_closed_task_reap(&caller, effects.closed_tasks);
        None
    }

    /// Owe the answer of an open wait to whoever comes first: the wait, or the
    /// ordered stop.
    fn await_event(
        self: &Arc<Self>,
        connection: ConnectionId,
        id: u32,
        trace: CallTrace,
        wait: crate::tasks::wait::EventWait,
        owner_pages: bool,
    ) {
        let service = Arc::downgrade(self);
        let answer: crate::tasks::wait::Answer = Box::new(move |result| {
            let Some(service) = service.upgrade() else {
                return;
            };
            match result {
                Ok((mut result, delivery)) => {
                    if !owner_pages {
                        for item in &mut result.met {
                            if let Some(message) = &mut item.message {
                                message.proposal_verdict = None;
                            }
                        }
                    }
                    let written = delivery.map(|delivery| delivery.after_write(&service));
                    service.finish_answer(connection, id, trace, object(result), written);
                }
                Err(error) => service.finish_call(connection, id, trace, Err(error)),
            }
        });
        let Some(ticket) = self.mail.waits.owe(answer) else {
            return;
        };
        let service = self.clone();
        tokio::spawn(async move {
            let (tab, listens) = (wait.tab(), wait.listens());
            let mut result = wait.finish(connection).await;
            // Before the answer: the client can be through its turn within a moment after it.
            if let (Some((terminal, generation)), Ok((answer, _))) = (tab, &mut result)
                && answer.state != crate::wire::tasks::EventWaitResultState::Timeout
            {
                if listens && answer.state == crate::wire::tasks::EventWaitResultState::Met {
                    let letters = answer.messages.len();
                    answer.note = service
                        .pty
                        .wait_note(&service, &terminal, generation, letters);
                }
                service.pty.wait_ended(&service, &terminal, generation);
            }
            service.mail.waits.settle(ticket, result);
        });
    }

    fn finish_answer(
        &self,
        connection: ConnectionId,
        id: u32,
        trace: CallTrace,
        result: JsonObject,
        written: Option<Written>,
    ) {
        let at = trace.read_at;
        let frame = |ev| Success::new(id, at.unwrap_or(ev), result);
        let too_large = self.hub.respond_then(connection, id, frame, written);
        trace.emit(self, id, None, None, too_large);
    }

    fn finish_call(
        &self,
        connection: ConnectionId,
        id: u32,
        trace: CallTrace,
        result: Result<Option<JsonObject>, Error<ErrorCode>>,
    ) {
        let reason = result
            .as_ref()
            .err()
            .and_then(refusal_reason)
            .map(str::to_owned);
        let at = trace.read_at;
        let (code, too_large) = match result {
            Ok(Some(result)) => (
                None,
                self.hub.respond(connection, id, |ev| {
                    Success::new(id, at.unwrap_or(ev), result)
                }),
            ),
            // Subscribe and attach already queued their responses at the stream cut.
            Ok(None) => (None, false),
            Err(error) => (
                Some(error.code),
                self.hub.respond(connection, id, |ev| {
                    Failure::new(id, at.unwrap_or(ev), error)
                }),
            ),
        };
        trace.emit(self, id, code, reason.as_deref(), too_large);
    }

    fn execute(
        self: &Arc<Self>,
        connection: ConnectionId,
        principal: &Principal,
        caller: &Caller,
        call: &Call,
        request: &Request,
        effects: &mut ReplyEffects,
    ) -> Result<Execution, Error<ErrorCode>> {
        let (id, op) = (call.id, call.trace.op.as_str());
        let accounts = call.accounts;
        let profile_recovery = call.features.account_profile_recovery;
        let call_control = call.control;
        if !accounts
            && (matches!(request, Request::TerminalCreate(call) if call.args.accounts.is_some())
                || matches!(request, Request::TerminalRespawn(call) if call.args.accounts.is_some()))
        {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Negotiate accounts before passing terminal bindings",
                false,
                json!({"pointer": "/args/accounts"}),
            ));
        }
        if !call.features.worktree_cleanup
            && matches!(request, Request::WorktreeRemove(call) if call.args.cleanup.is_some())
        {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Negotiate worktree_cleanup before removing by the list",
                false,
                json!({"pointer": "/args/cleanup"}),
            ));
        }
        let agents = call.agents;
        if op.starts_with("speech.") && !call.features.speech {
            return Err(unsupported(op));
        }
        if (!agents || !accounts)
            && (matches!(request,Request::TerminalList(c) if c.args.past_sessions.is_some())
                || matches!(request,Request::TerminalCreate(c) if c.args.resume_past.is_some())
                || matches!(request,Request::AgentStart(c) if c.args.resume_past.is_some()))
        {
            return Err(unsupported(op));
        }
        let create_project = call.create_project;
        let tasks = call.tasks;
        let window_close = call.features.window_close;
        let restore_next_check = call.features.restore_next_check;
        let late_waits = call.features.late_waits;
        let worktree_cleanup = call.features.worktree_cleanup;
        if crate::wire::project_run::OPS.contains(&op) && !call.features.project_run {
            return Err(unsupported(op));
        }
        if !late_waits.refused_starts
            && (crate::wire::agents::REFUSED_START_OPS.contains(&op)
                || matches!(request, Request::AgentStart(call) if call.args.refusal_id.is_some()))
        {
            return Err(unsupported(op));
        }
        let op_id = call.trace.op_id.as_deref();
        let args = &call.args;
        if matches!(request, Request::AttachmentPut(_)) {
            if !matches!(caller, Caller::Owner)
                || !matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone)
            {
                return Err(grants::denied(caller.seat(), op, "owner_only"));
            }
            if !call.features.attachments {
                return Err(unsupported(op));
            }
        }
        let state = self.status_data();
        let core_only = matches!(request,
            Request::EventsSubscribe(call) if call.args.topics.as_slice() == [Topic::Core]);
        let status_or_unsubscribe = matches!(
            request,
            Request::CoreStatus(_) | Request::EventsUnsubscribe(_)
        );
        match state.core.state {
            CoreState::Stopping => return Err(Fault::ShuttingDown.into_error()),
            CoreState::Starting if !(core_only || status_or_unsubscribe) => {
                return Err(Fault::NotReady.into_error());
            }
            CoreState::Degraded
                if !(core_only
                    || status_or_unsubscribe
                    || matches!(request, Request::CoreReloadEnvironment(_))) =>
            {
                return Err(Fault::StoreUnavailable(state.store.state).into_error());
            }
            _ => {}
        }
        if crate::wire::owner_pages::OPS.contains(&op) {
            if self.window_close_pending() {
                return Err(Fault::ShuttingDown.into_error());
            }
            if !call.features.owner_pages {
                return Err(unsupported(op));
            }
            if request.has_approval() {
                return Err(grants::denied(caller.seat(), op, "owner_only"));
            }
            let project = args
                .get("project_id")
                .and_then(Value::as_str)
                .ok_or_else(internal)?;
            let receipt = op_id
                .map(|id| receipts::request(principal, state.core.instance_id, op, id, args))
                .transpose()?;
            let store = self.store_handle().ok_or_else(internal)?;
            return self
                .trace_control_refusal(
                    principal,
                    op,
                    owner_pages::dispatch(
                        self,
                        &store,
                        caller,
                        principal,
                        (op, project),
                        request,
                        receipt,
                    ),
                )
                .map(Execution::Reply);
        }
        self.trace_control_refusal(
            principal,
            op,
            grants::coarse(caller, principal, op, request, call.control),
        )?;
        if matches!(
            request,
            Request::MeetingList(_)
                | Request::MeetingImport(_)
                | Request::MeetingGet(_)
                | Request::MeetingCancel(_)
                | Request::MeetingDelete(_)
                | Request::AccountImportPreview(_)
                | Request::AccountImportConfirm(_)
                | Request::AccountProfileReview(_)
                | Request::AccountProfileConfirm(_)
                | Request::AccountProfileCancel(_)
                | Request::AccountImportCancel(_)
                | Request::AccountOwnSkillsGet(_)
                | Request::AccountOwnSkillsPreview(_)
                | Request::AccountOwnSkillsSet(_)
                | Request::MeetingEdit(_)
        ) && (principal.kind != PrincipalKind::Owner
            || principal.via != crate::wire::common::AuthScheme::Peer)
        {
            return Err(grants::denied(caller.seat(), op, "owner_only"));
        }
        let local_close = matches!(
            request,
            Request::CorePrepareWindowClose(_) | Request::CoreCancelWindowClose(_)
        );
        let close_feature = local_close
            || matches!(
                request,
                Request::CoreSetCloseBehavior(_) | Request::CoreDismissRestoreSummary(_)
            );
        if close_feature && !call.features.window_close {
            return Err(unsupported(op));
        }
        if local_close
            && (principal.kind != PrincipalKind::Owner
                || principal.via != crate::wire::common::AuthScheme::Peer)
        {
            return Err(grants::denied(caller.seat(), op, "owner_only"));
        }
        if self.window_close_pending() && !(local_close || status_or_unsubscribe) {
            return Err(Fault::ShuttingDown.into_error());
        }
        // A request its device sent before a revoke gets no further (core IPC §4.7); the effects
        // below pass the fence again as they take place.
        if self.lan.fence.pass(principal).is_err() {
            return Err(Fault::CapabilityRevoked.into_error());
        }

        let receipt = op_id
            .map(|id| receipts::request(principal, state.core.instance_id.clone(), op, id, args))
            .transpose()?;
        if receipt.is_some() || !matches!(caller, Caller::Owner) {
            let store = self.store_handle().ok_or_else(internal)?;
            if let Some(receipt) = &receipt
                && !crate::wire::account_keys::accepts_key(op)
            {
                let replay = {
                    let store = store.lock().expect("store poisoned");
                    let replay = receipt.check(&*store);
                    if let Ok(Some(result)) = &replay {
                        effects.closing_ci_read = self.closing_ci_read(request, result);
                    }
                    replay
                };
                if let Some(replay) = self.trace_control_refusal(principal, op, replay)? {
                    return Ok(Execution::Reply(replay));
                }
            }
            let scoped = grants::scope(
                &store.lock().expect("store poisoned"),
                caller,
                principal,
                op,
                request,
                args,
            );
            self.trace_control_refusal(principal, op, scoped)?;
        }
        // Before admission, so the agent corrects the text and sends again.
        crate::tasks::clock_claims::refuse_future(caller, request)?;
        if request.has_approval()
            && !matches!(
                request,
                Request::AgentStart(_)
                    | Request::AgentRelaunch(_)
                    | Request::AgentStop(_)
                    | Request::RoleKeep(_)
                    | Request::RoleReap(_)
                    | Request::RoleRemove(_)
                    | Request::WorktreeCreate(_)
                    | Request::WorktreeRemove(_)
                    | Request::ControlSessionOpen(_)
                    | Request::TaskDispatch(_)
                    | Request::ReviewAllowSameMaker(_)
            )
        {
            return Err(unsupported(op));
        }
        let approval_id = request.approval_id();
        // `strictness.set` takes no approval: the press itself sets the step.
        if approval_id.is_some() || matches!(request, Request::StrictnessSet(_)) {
            let approval = approvals::Request::by_value(principal, op, args, approval_id)?;
            self.approvals.came_back(self, &approval, connection)?;
            if approval_id.is_some() {
                self.approvals.validate_token(self, &approval)?;
            }
        }
        if let Request::EventWait(request) = request {
            return crate::tasks::wait::prepare(self, caller, &request.args)
                .map(Execution::EventWait);
        }
        if crate::wire::tasks::OPS.contains(&op) {
            return self
                .dispatch_task(caller, principal, call, request, effects)
                .map(Execution::Reply);
        }

        let mut result = match request {
            Request::MeetingList(_)
            | Request::MeetingImport(_)
            | Request::MeetingGet(_)
            | Request::MeetingCancel(_)
            | Request::MeetingDelete(_)
            | Request::MeetingEdit(_) => self.dispatch_meeting(request)?,
            Request::CoreStatus(_) => object(StatusResult {
                // Read before the summary: what settles in between is in the summary already.
                restore_pending: (call.features.restore_limit_unknown || restore_next_check)
                    && self.restore_pending(),
                close_behavior: call
                    .features
                    .window_close
                    .then(|| self.close_behavior())
                    .flatten(),
                restore_summary: (window_close || restore_next_check)
                    .then(|| self.restore_summary())
                    .flatten()
                    .map(|lines| {
                        lines
                            .into_iter()
                            .map(|mut line| {
                                if !restore_next_check {
                                    line.next_check_at = None;
                                }
                                if !call.features.restore_limit_unknown {
                                    line.entry = line.entry.before_limit_unknown();
                                }
                                line
                            })
                            .collect()
                    }),
                state,
                limits: self.limits.clone(),
                control: Some(self.control_availability.clone()),
                sandbox: Some(crate::wire::session::SandboxAvailability {
                    worktree: crate::pty::worktree_sandbox_availability(self),
                }),
            }),
            Request::CoreAutostart(_) => autostart_result(self.platform.lifetime.autostart())?,
            Request::CoreSetAutostart(call) => {
                let _pass = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                autostart_result(
                    self.platform
                        .lifetime
                        .set_autostart(call.args.enabled, IfCoreRunning::Keep),
                )?
            }
            Request::CoreSetCloseBehavior(call) => {
                self.set_close_behavior(principal, call.args.behavior)?;
                object(json!({"behavior": call.args.behavior}))
            }
            Request::CorePrepareWindowClose(call) => self.prepare_window_close(
                connection,
                receipt.as_ref().ok_or_else(internal)?,
                call.args.restore.unwrap_or(true),
            )?,
            Request::CoreCancelWindowClose(_) => {
                self.cancel_window_close()?;
                object(json!({}))
            }
            Request::CoreDismissRestoreSummary(_) => {
                self.dismiss_restore_summary(principal)?;
                object(json!({}))
            }
            Request::CoreSetProjectsRoot(call) => object(self.set_projects_root(&call.args.path)?),
            Request::CoreSetFolderTrust(call) => {
                object(self.set_folder_trust(call.args.skip_folder_trust)?)
            }
            Request::PickPolicyGet(_)
            | Request::PickPolicyReplace(_)
            | Request::PickHoldList(_)
            | Request::PickHoldSet(_)
            | Request::PickHoldLift(_)
            | Request::PickExceptionRecord(_)
            | Request::PickHistory(_) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let result = pick_calls::dispatch(self, &store, caller, request, receipt.as_ref())
                    .map_err(|refusal| pick_calls::for_principal(refusal, principal));
                self.trace_control_refusal(principal, op, result)?
            }
            Request::SettingsList(_) => object(SettingsListResult {
                settings: self.settings_here(),
            }),
            Request::SettingsGet(call) => self.setting(
                principal,
                &call.args.id,
                call.args.project_id.as_deref(),
                None,
            )?,
            Request::SettingsSet(call) => self.setting(
                principal,
                &call.args.id,
                call.args.project_id.as_deref(),
                Some(settings_calls::SettingChange::Set(&call.args.value)),
            )?,
            Request::SettingsReset(call) => self.setting(
                principal,
                &call.args.id,
                call.args.project_id.as_deref(),
                Some(settings_calls::SettingChange::Reset),
            )?,
            Request::CoreReloadEnvironment(_) => {
                let environment = self.reload_environment(true).map_err(|cause| match cause {
                    ade_platform::PlatformError::Timeout { after, .. } => error(
                        ErrorCode::Timeout,
                        "Environment reload timed out",
                        true,
                        json!({"what": "environment", "after_ms": after.as_millis() as u64}),
                    ),
                    error_from_platform => error(
                        ErrorCode::OsError,
                        "The platform could not reload the environment",
                        false,
                        json!({"platform_code": error_from_platform.code(), "op": op}),
                    ),
                })?;
                object(ReloadEnvironmentResult { environment })
            }
            Request::EventsSubscribe(call) => {
                let slot = self.store.read().expect("store slot poisoned");
                let store = slot
                    .as_ref()
                    .map(|store| store.lock().expect("store poisoned"));
                if let (Some(store), Some(project)) =
                    (store.as_ref(), call.args.project_id.as_deref())
                    && !store
                        .project(project)
                        .map_err(|_| internal())?
                        .is_some_and(|row| row.removed_at.is_none())
                {
                    return Err(not_found("project", project));
                }
                let mut snapshot = if call.args.snapshot == Some(true) {
                    Some(
                        snapshot(
                            self,
                            &call.args,
                            store.as_deref(),
                            (
                                agents,
                                accounts,
                                create_project,
                                window_close,
                                restore_next_check,
                                profile_recovery,
                                late_waits,
                            ),
                        )
                        .map_err(|_| internal())?,
                    )
                } else {
                    None
                };
                // Hold the same lock through the snapshot cut and publishing live samples.
                let machine = call
                    .args
                    .topics
                    .contains(&Topic::Machine)
                    .then(|| self.machine_load.lock().expect("machine load poisoned"));
                if let (Some(snapshot), Some(machine)) = (&mut snapshot, &machine) {
                    snapshot.machine_load = Some((**machine).clone());
                }
                let local_owner = principal.kind == PrincipalKind::Owner;
                if (!call_control || !local_owner)
                    && let Some(operations) = snapshot
                        .as_mut()
                        .and_then(|snapshot| snapshot.operations.as_mut())
                {
                    for operation in operations {
                        crate::wire::control::filter_operation(
                            operation,
                            call_control,
                            local_owner,
                        );
                    }
                }
                if !worktree_cleanup && let Some(snapshot) = &mut snapshot {
                    for worktree in snapshot.worktrees.iter_mut().flatten() {
                        worktree.pinned_at = None;
                    }
                    for operation in snapshot.operations.iter_mut().flatten() {
                        crate::wire::worktrees::hide_cleanup(operation);
                    }
                }
                self.subscribe_at_core_cut(connection, id, &call.args, |state| {
                    if let Some(snapshot) = &mut snapshot
                        && call.args.topics.contains(&Topic::Core)
                    {
                        snapshot.core = Some(state.clone());
                    }
                    snapshot
                })
                .map_err(Fault::into_error)?;
                return Ok(Execution::Replied);
            }
            Request::EventsUnsubscribe(call) => {
                let sub = call.args.sub;
                if !self.hub.unsubscribe(connection, sub) {
                    return Err(not_found("subscription", sub));
                }
                object(UnsubscribeResult { sub })
            }
            Request::ProjectCi(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let project_id = &call.args.project_id;
                store
                    .lock()
                    .expect("store poisoned")
                    .project(project_id)
                    .map_err(|_| internal())?
                    .filter(|row| row.removed_at.is_none())
                    .ok_or_else(|| not_found("project", project_id))?;
                object(self.ci.read(self, project_id))
            }
            Request::OperationGet(call) => {
                let op_id = Uuid::parse_str(&call.args.op_id).map_err(|_| internal())?;
                let slot = self.store.read().expect("store slot poisoned");
                let store = slot
                    .as_ref()
                    .ok_or_else(internal)?
                    .lock()
                    .expect("store poisoned");
                let operation = receipts::get_visible(
                    &*store,
                    principal,
                    op_id,
                    agents,
                    accounts,
                    create_project,
                    profile_recovery,
                );
                drop(store);
                drop(slot);
                let mut operation = self.trace_control_refusal(principal, op, operation)?;
                crate::wire::control::filter_operation(
                    &mut operation,
                    call_control,
                    principal.kind == PrincipalKind::Owner,
                );
                if !worktree_cleanup {
                    crate::wire::worktrees::hide_cleanup(&mut operation);
                }
                if !tasks && crate::wire::tasks::OPS.contains(&operation.op.as_str()) {
                    return Err(not_found("operation", op_id));
                }
                object(OperationGetResult { operation })
            }
            Request::TerminalAttach(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                self.pty
                    .attach(self, &store, connection, id, &call.args, principal)?;
                return Ok(Execution::Replied);
            }
            Request::AttachmentPut(call) => {
                return self
                    .attachments
                    .put(self, connection, principal, &call.args);
            }
            Request::TerminalInput(call) => {
                return self
                    .pty
                    .input(self, connection, &call.args, &self.lan.fence, principal)
                    .map(Execution::Input);
            }
            Request::LanStatus(_) => object(self.lan.status()),
            Request::NotificationsStatus(_) => object(self.notifications.status()),
            Request::NotificationsConfigure(call) => {
                object(self.notifications.configure(self, call.args)?)
            }
            Request::NotificationsConnectTelegram(_) => object(self.notifications.connect(self)?),
            Request::NotificationsDisconnectTelegram(_) => {
                object(self.notifications.disconnect(self)?)
            }
            Request::LanConfigure(call) => object(self.lan.configure(self, call.args)?),
            Request::LanPairingCode(_) => object(self.lan.pairing_code()?),
            Request::DeviceList(_) => object(self.lan.devices()),
            Request::DeviceRevoke(call) => object(self.lan.revoke(self, &call.args.device_id)?),
            Request::DevicePair(call) => object(self.lan.pair(self, &call.args)?),
            Request::RemoteStatus(_) => object(self.remote.status()),
            Request::RemotePairingOffer(_) => object(self.remote.pairing_offer(self)?),
            Request::RemotePair(call) => {
                object(self.lan.pair_remote(self, connection, &call.args)?)
            }
            Request::AccountDetect(call) => object(self.detect_accounts(&call.args)?),
            Request::AccountProbeHome(call) => object(self.probe_home(&call.args)?),
            Request::AccountMoveGet(call) => {
                let id = &call.args.move_id;
                let moved = self
                    .read_rows(&mut effects.read_at, |store| {
                        store.account_move(id).map_err(|_| internal())
                    })?
                    .ok_or_else(|| not_found("account_move", id))?;
                object(crate::wire::accounts::MoveResult {
                    r#move: moved.view(),
                })
            }
            Request::AccountMovePreview(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                self.pty.preview_account_move(self, &store, &call.args)?
            }
            Request::AccountInstallGet(call) => object(self.install_status(call.args.client)?),
            Request::AccountClientIcons(_) => object(ClientIconsResult {
                icons: self.client_icons.clone(),
            }),
            Request::AccountModelOptions(request) => {
                let args = &request.args;
                let selection = ResolveArgs {
                    client: args.client,
                    account_id: args.account_id.clone(),
                    role_id: args.role_id.clone(),
                    project_id: args.project_id.clone(),
                };
                if call.features.account_model_catalog {
                    object(self.model_catalog_with_profile_status(
                        call.features.account_profile_status,
                        &selection,
                        || {
                            if args.passive == Some(true) {
                                self.read_model_catalog_passive(&selection)
                            } else {
                                self.read_model_catalog(&selection)
                            }
                        },
                    )?)
                } else {
                    object(self.account_model_options(&selection)?)
                }
            }
            Request::AccountModelOptionsRefresh(request) => {
                let args = &request.args;
                let selection = ResolveArgs {
                    client: args.client,
                    account_id: Some(args.account_id.clone()),
                    role_id: None,
                    project_id: None,
                };
                let result = self.model_catalog_with_profile_status(
                    call.features.account_profile_status,
                    &selection,
                    || self.refresh_model_catalog(principal, args),
                )?;
                // A refresh of Claude Code's list reads the account's limits with it.
                if args.client == AccountClient::ClaudeCode {
                    let scope = crate::pty::GateScope::Account(args.account_id.clone());
                    self.pty.check_gates(self, scope);
                }
                object(result)
            }
            Request::AccountResolve(call) => {
                let mut result =
                    self.resolve_account_gated(&call.args, Gates::of(principal), false)?;
                result.paid_elsewhere = crate::pty::lifecycle::roles::resolved_codex_payer(
                    self,
                    &call.args,
                    &result.binding,
                );
                object(result)
            }
            Request::AccountCheckSignIn(call) => {
                let id = &call.args.account_id;
                if call.args.same_account == Some(true) {
                    object(self.same_account(id, Some(principal))?)
                } else {
                    object(self.check_sign_in(id, Some(principal))?)
                }
            }
            Request::AccountPaceSet(request) => {
                if !matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
                    return Err(grants::denied(caller.seat(), op, "owner_only"));
                }
                if !call.features.account_pace {
                    return Err(error(
                        ErrorCode::UnknownOp,
                        "Unknown operation",
                        false,
                        json!({"op": op}),
                    ));
                }
                object(self.set_account_pace(principal, &request.args)?)
            }
            Request::AccountReadLimits(call) => {
                let result = self.read_account_limits(&call.args.account_id)?;
                self.pty.check_gates(
                    self,
                    crate::pty::GateScope::Account(call.args.account_id.clone()),
                );
                object(result)
            }
            Request::AccountQwenConsoleReport(call) => {
                self.report_qwen_console(&call.args)?;
                object(json!({}))
            }
            Request::AgentQuestion(call) => object(self.pty.question(self, &call.args)?),
            Request::AgentAnswer(call) => {
                return self
                    .pty
                    .answer(self, principal, &call.args)
                    .map(Execution::Answer);
            }
            Request::AgentGoOn(call) => object(self.pty.let_go_on(self, principal, &call.args)?),
            Request::DialogueTurn(call) => {
                object(self.pty.dialogue_turn(self, principal, &call.args)?)
            }
            Request::DialogueRead(read) => {
                let owner = matches!(caller, Caller::Owner);
                object(self.read_dialogue(
                    &read.args,
                    owner,
                    call.features.speech,
                    &mut effects.read_at,
                )?)
            }
            Request::SpeechState(_) => object(self.speech.state()),
            Request::SpeechDownload(call) => object(
                self.speech
                    .download(&call.args.voice, &call.args.licence_revision)?,
            ),
            Request::SpeechCancelDownload(call) => {
                object(self.speech.cancel_download(&call.args.voice)?)
            }
            Request::SpeechDelete(call) => object(self.speech.delete(self, &call.args.voice)?),
            Request::SpeechSpeak(call) => {
                let job = match &call.args {
                    crate::wire::speech::Speak::Preview { preview } => self.speech.preview(
                        self,
                        connection,
                        principal,
                        &preview.voice,
                        preview.language,
                    )?,
                    crate::wire::speech::Speak::Reply { reply, language } => {
                        let (generation, _) = self.dialogue_generation(
                            &reply.terminal_id,
                            matches!(caller, Caller::Owner),
                        )?;
                        let text = crate::dialogue::speech::resolve(
                            self.platform.paths.as_ref(),
                            &generation,
                            reply,
                        )
                        .ok_or_else(|| crate::speech::conflict("reply_unavailable"))?;
                        self.speech
                            .speak(self, connection, principal, reply, &text, *language)?
                    }
                };
                object(job)
            }
            Request::SpeechNext(call) => {
                self.speech.next(connection, call.args.job_id)?;
                object(json!({}))
            }
            Request::SpeechStop(call) => {
                self.speech.stop(self, connection, Some(call.args.job_id));
                object(json!({}))
            }
            Request::DialogueConfigureCodex(call) => {
                if !matches!(caller, Caller::Owner) {
                    return Err(grants::denied(
                        caller.seat(),
                        "dialogue.configure_codex",
                        "owner_only",
                    ));
                }
                object(self.configure_codex(&call.args)?)
            }
            Request::AgentHandoverPack(call) => object(self.handover_pack(&call.args)?),
            Request::RoleRecoverySet(call) => {
                // recovery.md: only the owner edits the policy or its authority.
                if !matches!(caller, Caller::Owner) {
                    return Err(grants::denied(
                        caller.seat(),
                        "role.recovery.set",
                        "owner_only",
                    ));
                }
                let store = self.store_handle().ok_or_else(internal)?;
                object(
                    self.pty
                        .set_role_recovery(self, &store, principal, &call.args)?,
                )
            }
            Request::ProjectRunShow(call) => self.read_rows(&mut effects.read_at, |store| {
                crate::project_run::show(self, store, &call.args.project_id)
            })?,
            Request::RoleRecoveryHistory(call) => {
                object(self.read_rows(&mut effects.read_at, |store| {
                    crate::supervisor::duty::history(store, &call.args)
                })?)
            }
            Request::RoleList(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let store = store.lock().expect("store poisoned");
                let mut roles = store
                    .roles(
                        call.args.project_id.as_deref(),
                        call.args.include_removed.unwrap_or(false),
                    )
                    .map_err(|_| internal())?;
                for role in &mut roles {
                    self.pty.live_role_view(&store, role);
                }
                let held_work =
                    if matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone) {
                        store
                            .held_work(call.args.project_id.as_deref())
                            .map_err(|_| internal())?
                    } else {
                        Vec::new()
                    };
                object(RoleListResult { roles, held_work })
            }
            Request::AgentUsage(call) => {
                let args = &call.args;
                let from = usage_timestamp(&args.from, "/args/from")?;
                let to = args
                    .to
                    .as_deref()
                    .map(|to| usage_timestamp(to, "/args/to"))
                    .transpose()?;
                let after = args
                    .after
                    .as_ref()
                    .map(|key| usage_timestamp(&key.hour, "/args/after/hour"))
                    .transpose()?;
                object(self.read_rows(&mut effects.read_at, |store| {
                    store
                        .usage(args, from, to, after, self.limits.max_frame_bytes)
                        .map_err(|_| internal())
                })?)
            }
            Request::UsageLimits(call) => object(self.usage_limits(&call.args)?),
            Request::UsageLimitsWatch(call) => {
                self.watch_visible_limits(connection, &call.args)?;
                object(json!({}))
            }
            Request::UsageSpend(call) => object(self.usage_spend(&call.args)?),
            Request::UsageModels(call) => self.usage_models(&call.args, tasks)?,
            Request::LocalModelsGet(_) => object(self.local_models.view()),
            Request::SearchQuery(query) => {
                let reach = |negotiated: bool, list: &str| {
                    if !negotiated {
                        Some(SkipReason::Feature)
                    } else if !super::granted(principal, list) {
                        Some(SkipReason::Grant)
                    } else {
                        None
                    }
                };
                let access = crate::search::Access {
                    project: reach(true, "project.list"),
                    role: reach(agents, "role.list"),
                    task: reach(tasks, "task.list"),
                    mail: reach(tasks, "mail.list"),
                };
                // The store's lock only while the search opens its own read-only connection.
                let reader = {
                    let store = self.store_handle().ok_or_else(internal)?;
                    let store = store.lock().expect("store poisoned");
                    store.search_reader().map_err(|_| internal())?
                };
                object(crate::search::query(&reader, &query.args, &access)?)
            }
            Request::LocalModelsAction(call) => object(self.local_models.action(
                &tokio::runtime::Handle::current(),
                &self.platform.machine_load,
                &call.args,
            )?),
            Request::TerminalList(request) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let adoption = request
                    .args
                    .adoption
                    .as_ref()
                    .map(|query| {
                        self.pty.adoption_preview(
                            self,
                            &store,
                            principal,
                            request.args.project_id.as_deref(),
                            query,
                        )
                    })
                    .transpose()?;
                let mut list = self.pty.list(self, &store, &request.args)?;
                list.adoption = adoption;
                if let Some(query) = &request.args.past_sessions {
                    list.past_sessions = Some(crate::pty::lifecycle::past_sessions(
                        self,
                        &store,
                        principal,
                        request.args.project_id.as_deref(),
                        query,
                    )?);
                }
                for terminal in &mut list.terminals {
                    terminal.filter_features((
                        agents,
                        accounts,
                        window_close,
                        restore_next_check,
                        late_waits,
                    ));
                }
                object(list)
            }
            Request::ControlContext(_) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let store = store.lock().expect("store poisoned");
                let mut result = grants::context(&store, principal, call.features)?;
                if let Some(role) = result.role.as_mut() {
                    self.pty.live_role_view(&store, role);
                }
                object(result)
            }
            Request::AgentStart(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let (start, attempt) = {
                    let store = store.lock().expect("store poisoned");
                    let start = refused_starts::prepared(&store, &call.args)?;
                    let attempt = refused_starts::Attempt::start(&store, principal, caller, &start);
                    (start, attempt)
                };
                let receipt = receipt.as_ref().ok_or_else(internal)?;
                let approval = call
                    .approval
                    .as_ref()
                    .map(|approval| approval.approval_id.as_str());
                let mut result = self
                    .pty
                    .start_role_as(self, &store, receipt, caller, &start, approval);
                if start.refusal_id.is_some()
                    && start.task.is_some()
                    && result.as_ref().is_err_and(|failure| !failure.admitted)
                {
                    let current = refused_starts::prepared(
                        &store.lock().expect("store poisoned"),
                        &call.args,
                    );
                    if let Ok(current) = current
                        && current.task.is_none()
                    {
                        result = self
                            .pty
                            .start_role_as(self, &store, receipt, caller, &current, approval);
                    }
                }
                if let Some(attempt) = attempt {
                    attempt.finish(self, &store, &result);
                }
                result?
            }
            Request::AgentRelaunch(call) => {
                if call.args.read_mail.is_some() && !late_waits.read_waiting_mail {
                    return Err(error(
                        ErrorCode::Unsupported,
                        "This connection cannot ask an agent to read waiting mail",
                        false,
                        json!({"what": "read_waiting_mail"}),
                    ));
                }
                let store = self.store_handle().ok_or_else(internal)?;
                let attempt = call
                    .args
                    .read_mail
                    .is_none()
                    .then(|| {
                        refused_starts::Attempt::relaunch(
                            &store.lock().expect("store poisoned"),
                            caller,
                            &call.args,
                        )
                    })
                    .flatten();
                let result = self.pty.relaunch_role(
                    self,
                    &store,
                    receipt.as_ref().ok_or_else(internal)?,
                    &call.args,
                    call.approval
                        .as_ref()
                        .map(|approval| approval.approval_id.as_str()),
                );
                if let Some(attempt) = attempt {
                    attempt.finish(self, &store, &result);
                }
                result?
            }
            Request::AgentRefusedStartGet(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let store = store.lock().expect("store poisoned");
                let _access = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                refused_starts::get(&store, &call.args.refusal_id)?
            }
            Request::AgentRefusedStartDismiss(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                let store = store.lock().expect("store poisoned");
                let _access = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                refused_starts::dismiss(self, &store, &call.args.refusal_id)?
            }
            Request::CodexTaskStarts(_) => {
                if !matches!(caller, Caller::Owner) {
                    return Err(grants::denied(caller.seat(), op, "owner_only"));
                }
                let shared = self.store_handle().ok_or_else(internal)?;
                let store = shared.lock().expect("store poisoned");
                let _access = self
                    .lan
                    .fence
                    .pass(principal)
                    .map_err(|_| Fault::CapabilityRevoked.into_error())?;
                object(json!({"starts": crate::pty::list_codex_task_starts(&store)?}))
            }
            Request::CodexTaskStartAction(call) => {
                if !matches!(caller, Caller::Owner) {
                    return Err(grants::denied(caller.seat(), op, "owner_only"));
                }
                let shared = self.store_handle().ok_or_else(internal)?;
                self.pty
                    .codex_task_start_action(self, &shared, &call.args, principal)?;
                JsonObject::new()
            }
            Request::CodexTaskSetup(call) => {
                if !matches!(caller, Caller::Owner) {
                    return Err(grants::denied(caller.seat(), op, "owner_only"));
                }
                let shared = self.store_handle().ok_or_else(internal)?;
                self.pty.open_codex_task_setup(
                    self,
                    &shared,
                    receipt.as_ref().ok_or_else(internal)?,
                    &call.args.start_id,
                )?
            }
            Request::RoleRemove(call) => {
                let store = self.store_handle().ok_or_else(internal)?;
                self.pty.remove_role_with_approval(
                    self,
                    &store,
                    receipt.as_ref().ok_or_else(internal)?,
                    caller,
                    &call.args.role_id,
                    call.approval
                        .as_ref()
                        .map(|approval| approval.approval_id.as_str()),
                )?
            }
            Request::TerminalRead(call) => object(self.pty.read(
                self,
                self.store_handle().ok_or_else(internal)?.as_ref(),
                &call.args,
                (
                    agents,
                    accounts,
                    window_close,
                    restore_next_check,
                    late_waits,
                ),
            )?),
            Request::TerminalWait(call) => {
                return TerminalWait::prepare(self, &call.args, caller)
                    .map(Execution::TerminalWait);
            }
            Request::ControlApprovalWait(call) => {
                return approvals::Wait::prepare(self, principal, &call.args, caller)
                    .map(Execution::ApprovalWait);
            }
            Request::ControlApprovalList(call) => object(self.approvals.list(self, &call.args)?),
            Request::ControlApprovalDecide(call) => {
                object(self.approvals.decide(self, principal, &call.args)?)
            }
            Request::ControlSessionOpen(call) => {
                let approval = approvals::Request::by_value(
                    principal,
                    op,
                    args,
                    call.approval
                        .as_ref()
                        .map(|approval| approval.approval_id.as_str()),
                )?;
                object(sessions::open(self, principal, &approval, &call.args)?)
            }
            Request::ControlSessionList(_) => object(sessions::list(self)?),
            Request::ControlSessionEnd(call) => object(sessions::end(self, principal, &call.args)?),
            Request::RoleReap(call) => {
                let approval =
                    approvals::Request::by_value(principal, op, args, request.approval_id())?;
                object(self.pty.reap_roles(
                    self,
                    &self.store_handle().ok_or_else(internal)?,
                    caller,
                    principal,
                    &call.args,
                    &approval,
                )?)
            }
            Request::TerminalSend(_) => return Err(unsupported(op)),
            request => {
                let store = self.store_handle().ok_or_else(internal)?;
                dispatch_module(
                    self,
                    &store,
                    connection,
                    principal,
                    request,
                    receipt.as_ref(),
                    call,
                )?
            }
        };
        if !restore_next_check
            && let Some(terminal) = result.get_mut("terminal").and_then(Value::as_object_mut)
        {
            terminal.remove("next_check_at");
        }
        Ok(Execution::Reply(result))
    }

    /// A role asked ADE for something (tasks.md 2.4, the warnings). `listens`: it renewed the wait
    /// for its mail that it keeps open.
    fn note_request(
        &self,
        tab: (&str, u64),
        trace: &CallTrace,
        listens: bool,
        answer: Result<(), Option<&str>>,
    ) {
        let (op, order) = (&trace.op, trace.op_id.is_some());
        if listens {
            self.warnings.answered(tab, op, order, answer, now());
        } else {
            self.warnings.request(tab, op, order, answer, now());
        }
    }

    fn trace_control_refusal<T>(
        &self,
        principal: &Principal,
        op: &str,
        result: Result<T, Error<ErrorCode>>,
    ) -> Result<T, Error<ErrorCode>> {
        if let Err(refusal) = &result
            && refusal.code == ErrorCode::PermissionDenied
            && let Some(reason) = refusal.details.get("reason").and_then(Value::as_str)
        {
            let role = principal.role_id.as_ref().and_then(|id| {
                self.store_handle()?
                    .try_lock()
                    .ok()?
                    .role(id)
                    .ok()
                    .flatten()
            });
            self.platform.trace.emit(
                "ade-core",
                None,
                ade_platform::Stage::ControlRefused {
                    role: role.map(|role| role.key),
                    op: op.into(),
                    reason: reason.into(),
                },
            );
        }
        result
    }

    /// `dialogue.read` (adapters.md 13.2). The store lock is held for the lookup only;
    /// the file is read after it is released.
    fn read_dialogue(
        &self,
        args: &crate::wire::agents::DialogueReadArgs,
        owner: bool,
        speech: bool,
        at: &mut Option<Seq>,
    ) -> Result<crate::wire::agents::DialogueReadResult, Error<ErrorCode>> {
        if args.before.is_some() && args.after.is_some() {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Pass before or after, not both",
                false,
                json!({"pointer": "/args/after"}),
            ));
        }
        let target =
            self.read_rows(at, |store| dialogue_target(store, &args.terminal_id, owner))?;
        let read_error = |failure| match failure {
            crate::dialogue::ReadError::Expired => error(
                ErrorCode::CursorExpired,
                "The session file is shorter than the offset",
                false,
                json!({}),
            ),
            crate::dialogue::ReadError::Io(_) => internal(),
        };
        let Some((generation, managed)) = target.role else {
            return self
                .pty
                .read_hand_dialogue(args, target.terminal_generation)
                .ok_or_else(|| not_found("role_tab", &args.terminal_id))?
                .map_err(read_error);
        };
        let senders = self
            .pty
            .dialogue_senders(self, &args.terminal_id, &generation)?;
        let options = crate::dialogue::ReadOptions {
            senders: Some(&senders),
            unwrap_pastes: true,
            ..Default::default()
        };
        let mut result =
            crate::dialogue::read_with(&generation, args, options).map_err(read_error)?;
        if speech
            && let (Some(start), Some(end), Some(items)) =
                (result.start, result.end, result.items.as_deref())
        {
            result.speech_replies = crate::dialogue::speech::references(
                self.platform.paths.as_ref(),
                &generation,
                &args.terminal_id,
                start..end,
                items,
                args.after.is_some(),
            );
        }
        if owner
            && result.client == AccountClient::Codex
            && result.reason == Some(DialogueUnavailable::SessionPending)
        {
            result.codex_setup = Some(self.codex_setup(&generation, managed));
        }
        Ok(result)
    }

    fn dialogue_generation(
        &self,
        terminal_id: &str,
        owner: bool,
    ) -> Result<(crate::claude::Generation, bool), Error<ErrorCode>> {
        let store = self.store_handle().ok_or_else(internal)?;
        let store = store.lock().expect("store poisoned");
        dialogue_target(&store, terminal_id, owner)?
            .role
            .ok_or_else(|| not_found("role_tab", terminal_id))
    }

    pub(super) fn overload(&self, connection: ConnectionId, principal: &Principal, mut call: Call) {
        let fault = Fault::TooManyRequests(self.limits.max_inflight);
        let too_large = self.hub.respond(connection, call.id, |ev| {
            response_failure(call.id, ev, fault)
        });
        call.trace.caller = log_caller(principal);
        call.trace.emit(
            self,
            call.id,
            Some(ErrorCode::TooManyRequests),
            None,
            too_large,
        );
    }

    /// Answers a word to an agent whose stop has not ended in time: the agent was told nothing.
    pub(super) fn refuse_unheard(
        &self,
        connection: ConnectionId,
        principal: &Principal,
        mut word: Call,
    ) {
        word.trace.caller = log_caller(principal);
        let refusal = error(
            ErrorCode::Timeout,
            "The agent is still being stopped",
            true,
            json!({"what": "stop", "after_ms": WORD_WAIT.as_millis() as u64}),
        );
        self.finish_call(connection, word.id, word.trace, Err(refusal));
    }

    pub(super) fn notification(
        self: &Arc<Self>,
        connection: ConnectionId,
        message: Value,
        agents: bool,
        peer: Option<crate::homes::codex_process::ProcessStamp>,
        generation: Option<&(String, u64)>,
        restricted: bool,
    ) {
        if message.get("op").and_then(Value::as_str) == Some(REPORT_OP) {
            let mut message = message;
            if let Some(terminal) = translate_codex_hook(
                &mut message,
                peer,
                generation,
                |key| self.control_roles.sandboxed(key),
                |pid| self.platform.sandbox.namespace_pid(pid),
            ) {
                self.pty.wait_for_sandbox_launch(&terminal);
            }
            self.adapter_report(message, agents, peer, generation);
            return;
        }
        if restricted {
            self.trace("notification.dropped");
            return;
        }
        match self.decoder.requests.decode_notification(message) {
            Some(ack) => self.pty.ack(self, connection, &ack.args),
            None => self.platform.trace.emit(
                "ade-core",
                None,
                ade_platform::Stage::Core("notification.dropped"),
            ),
        }
    }
}

// Session containment has no capability binding. The reported generation only
// selects a sandbox, never a process. Admission still requires the peer's parent
// and the recorded native process to match the translated stamp exactly.
fn translate_codex_hook(
    message: &mut Value,
    peer: Option<crate::homes::codex_process::ProcessStamp>,
    generation: Option<&(String, u64)>,
    sandboxed: impl FnOnce(&(String, u64)) -> bool,
    namespace_pid: impl FnOnce(u32) -> Option<u32>,
) -> Option<String> {
    let parent = peer?;
    let args = &message["args"];
    if args["source"] != "codex_hook" || args["host"]["start"].as_u64()? != parent.start {
        return None;
    }
    let key = (
        args["terminal_id"].as_str()?.to_owned(),
        args["generation"].as_u64()?,
    );
    if generation.is_some_and(|bound| bound != &key)
        || !sandboxed(&key)
        || args["host"]["pid"].as_u64()? != u64::from(namespace_pid(parent.pid)?)
    {
        return None;
    }
    message["args"]["host"]["pid"] = Value::from(parent.pid);
    Some(key.0)
}

impl CallTrace {
    fn emit(
        &self,
        service: &Service,
        id: u32,
        code: Option<ErrorCode>,
        reason: Option<&str>,
        too_large: bool,
    ) {
        let op_id = self
            .op_id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
            .filter(|id| id.get_version_num() == 7);
        let error = if too_large {
            Some(ErrorCode::ResponseTooLarge)
        } else {
            code
        };
        let tag = json!({
            "op": self.op,
            "id": id,
            "op_id": op_id,
            "error": error,
            "elapsed_ms": self.received_at.elapsed().as_millis(),
        });
        if let Some(code) = error
            && !(self.hook_status && code == ErrorCode::PermissionDenied)
        {
            let op = if self.known_op { &self.op } else { "unknown" };
            let reason =
                (code == ErrorCode::PermissionDenied).then(|| reason.unwrap_or("unspecified"));
            tracing::warn!(op = %op, code = %crate::log::wire(&code), caller = %self.caller,
                reason = reason.map(tracing::field::display), "request failed");
        }
        service.platform.trace.emit(
            &tag.to_string(),
            None,
            ade_platform::Stage::Core("request.finished"),
        );
    }
}

fn dialogue_target(
    store: &Store,
    terminal_id: &str,
    owner: bool,
) -> Result<DialogueTarget, Error<ErrorCode>> {
    let terminal = store
        .terminal(terminal_id)
        .map_err(|_| internal())?
        .filter(|terminal| terminal.closed_at.is_none())
        .ok_or_else(|| not_found("terminal", terminal_id))?;
    let Some(generation) = store
        .claude_generation(&terminal.id, terminal.generation)
        .map_err(|_| internal())?
    else {
        return Ok(DialogueTarget {
            terminal_generation: terminal.generation,
            role: None,
        });
    };
    let mut managed = false;
    if owner
        && generation.binding.client == AccountClient::Codex
        && generation.binding.session.verification == AdapterVerification::Pending
        && let Some(binding) = store
            .claude_account(&terminal.id, terminal.generation)
            .map_err(|_| internal())?
    {
        managed = store
            .account(&binding.account_id)
            .map_err(|_| internal())?
            .is_some_and(|record| {
                record.account.projection == crate::wire::accounts::Projection::Ade
            });
    }
    Ok(DialogueTarget {
        terminal_generation: terminal.generation,
        role: Some((generation, managed)),
    })
}

fn log_caller(principal: &Principal) -> &'static str {
    use crate::wire::common::AuthScheme;
    match principal.kind {
        PrincipalKind::Role if principal.via == AuthScheme::Peer => "hook",
        PrincipalKind::Role => "role",
        PrincipalKind::Owner | PrincipalKind::Phone => "person",
        PrincipalKind::Duty | PrincipalKind::Cli if principal.session.is_some() => "session",
        PrincipalKind::Duty | PrincipalKind::Cli | PrincipalKind::Pairing => "outside",
    }
}

fn dispatch_module(
    service: &Arc<Service>,
    store: &Arc<Mutex<Store>>,
    connection: ConnectionId,
    principal: &Principal,
    request: &Request,
    receipt: Option<&receipts::Receipt>,
    features: &Call,
) -> Result<JsonObject, Error<ErrorCode>> {
    match request {
        Request::AccountList(call) => service
            .list_accounts(&store.lock().expect("store poisoned"), call.args.client)
            .map(object)
            .map_err(|_| internal()),
        Request::AccountLimitPolicyGet(call) => {
            service.limit_policy_get(&store.lock().expect("store poisoned"), &call.args)
        }
        Request::AccountLimitPolicySet(call) => {
            service.limit_policy_set(store, principal, &call.args)
        }
        Request::AccountPlanGet(call) => service.account_plan_editor(
            &store.lock().expect("store poisoned"),
            call.args.project_id.as_deref(),
        ),
        Request::AccountPlanSet(call) => {
            let result = service.save_account_plan(
                &mut store.lock().expect("store poisoned"),
                principal,
                &call.args,
                (
                    features.features.account_plan_all,
                    features.features.account_limit_policy,
                ),
            )?;
            if let Some(project) = &call.args.project_id {
                service
                    .pty
                    .check_gates(service, crate::pty::GateScope::Project(project.clone()));
            }
            Ok(result)
        }
        Request::AccountPlanPreview(call) => service.account_plan_preview(store, &call.args),
        Request::AccountProjectGet(call) => service
            .account_project(
                &store.lock().expect("store poisoned"),
                &call.args.project_id,
            )
            .map(object),
        Request::AccountProjectionGet(call) => service
            .projection_get(
                &store.lock().expect("store poisoned"),
                &call.args.account_id,
            )
            .map(object),
        Request::AccountProjectionApply(call) => service
            .projection_apply(store, &call.args.account_id)
            .map(object),
        Request::AccountProjectionRollback(call) => service
            .projection_rollback(store, &call.args.account_id, call.args.manifest)
            .map(object),
        Request::AccountProjectionResolve(call) => service
            .projection_resolve(
                store,
                &call.args.account_id,
                &call.args.pause_id,
                call.args.choice,
            )
            .map(object),
        Request::AccountProjectSet(call) => service
            .set_account_project(
                &mut store.lock().expect("store poisoned"),
                principal,
                &call.args,
                features.features.account_limit_policy,
            )
            .map(|result| {
                service.pty.check_gates(
                    service,
                    crate::pty::GateScope::Project(call.args.project_id.clone()),
                );
                object(result)
            }),
        Request::AccountProfileReview(call) => service.profile_review(&call.args.account_id),
        Request::AccountProfileConfirm(call) => service.profile_confirm(
            receipt.ok_or_else(internal)?,
            &call.args.review_id,
            call.args.accept_new_registration,
        ),
        Request::AccountProfileCancel(call) => service.profile_cancel(&call.args.review_id),
        Request::AccountImportPreview(call) => service.import_preview(&call.args).map(object),
        Request::AccountImportConfirm(call) => {
            service.import_confirm(&call.args.preview_id).map(object)
        }
        Request::AccountImportCancel(call) => {
            service.import_cancel(&call.args.preview_id);
            Ok(JsonObject::new())
        }
        Request::AccountOwnSkillsGet(_) => service.own_skills_get().map(object),
        Request::AccountOwnSkillsPreview(call) => {
            service.own_skills_preview(&call.args).map(object)
        }
        Request::AccountOwnSkillsSet(call) => service.own_skills_set(&call.args).map(object),
        Request::AccountRegister(call) => {
            service.register_account(receipt.ok_or_else(internal)?, &call.args)
        }
        Request::AccountCreate(call) => {
            service.create_account(receipt.ok_or_else(internal)?, &call.args)
        }
        Request::AccountKeyAdd(call) => {
            service.account_key_add(receipt.ok_or_else(internal)?, principal, &call.args)
        }
        Request::AccountKeyCheck(call) => service
            .account_key_check(principal, &call.args.account_id)
            .map(object),
        Request::AccountKeyReplace(call) => {
            service.account_key_replace(receipt.ok_or_else(internal)?, principal, &call.args)
        }
        Request::AccountKeyRemove(call) => service.account_key_remove(
            receipt.ok_or_else(internal)?,
            principal,
            &call.args.account_id,
        ),
        Request::AccountKeyCleanup(call) => {
            let id = Uuid::parse_str(&call.args.op_id).map_err(|_| internal())?;
            service.account_key_cleanup(principal, id)
        }
        Request::AccountSpendingSet(call) => service.set_account_spending(
            &mut store.lock().expect("store poisoned"),
            receipt.ok_or_else(internal)?,
            principal,
            &call.args,
        ),
        Request::AccountGeneratorGet(call) => {
            service.generator_options(store, &call.args).map(object)
        }
        Request::AccountGeneratorPreview(call) => {
            service.generator_preview(store, &call.args).map(object)
        }
        Request::AccountGeneratorLayer(call) => service
            .generator_layer(store, principal, &call.args)
            .map(object),
        Request::AccountUpdate(call) => {
            service
                .update_account(store, principal, &call.args)
                .map(|result| {
                    service.pty.check_gates(
                        service,
                        crate::pty::GateScope::Account(call.args.account_id.clone()),
                    );
                    object(result)
                })
        }
        Request::AccountSetDefault(call) => service
            .set_default_account(
                &mut store.lock().expect("store poisoned"),
                principal,
                &call.args.account_id,
            )
            .map(object),
        Request::AccountRemove(call) => {
            service.remove_account(receipt.ok_or_else(internal)?, &call.args.account_id)
        }
        Request::AccountInstall(call) => {
            service.install_client(receipt.ok_or_else(internal)?, &call.args)
        }
        Request::AccountMove(call) => {
            service
                .pty
                .move_account(service, store, receipt.ok_or_else(internal)?, &call.args)
        }
        Request::AccountSignIn(call) => service.pty.sign_in(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args.account_id,
        ),
        Request::WorktreeList(call) => service.with_git_context(store, |context| {
            git_response(if principal.kind == PrincipalKind::Phone {
                git::read_worktrees(context, call.args.clone())
            } else {
                git::list_worktrees(context, call.args.clone())
            })
        }),
        Request::WorktreePin(call) => service.with_git_context(store, |context| {
            git_response(git::pin_worktree(context, &call.args))
        }),
        Request::WorktreeCleanupPlan(call) => {
            let settings = service.cleanup_settings(&call.args.project_id);
            service.with_git_context(store, |context| {
                git_response(git::cleanup_plan_with(context, &call.args, settings))
            })
        }
        Request::WorktreeCleanupLog(call) => service.with_git_context(store, |context| {
            git_response(git::cleanup_log(context, &call.args))
        }),
        Request::WorktreeChanges(call) => {
            let _permit = task_calls::reading_permit()?;
            service.with_git_context(store, |context| {
                git_response(git::worktree_changes(context, &call.args))
            })
        }
        Request::WorktreeCommits(call) => {
            let _permit = task_calls::reading_permit()?;
            service.with_git_context(store, |context| {
                git_response(git::worktree_commits(context, &call.args))
            })
        }
        Request::ProjectBranches(call) => {
            let _permit = task_calls::reading_permit()?;
            git_response(git::project_branches::list(service, store, &call.args))
        }
        Request::ProjectBranchPrepare(call) => {
            if !features.tasks || !super::granted(principal, "task.policy.set") {
                return Err(grants::denied(
                    None,
                    crate::wire::projects::BRANCH_PREPARE,
                    "owner_only",
                ));
            }
            service.with_git_context(store, |context| {
                git_response(git::project_branches::prepare(
                    service,
                    context,
                    &call.args,
                    || service.lan.fence.pass(principal).is_ok(),
                ))
            })
        }
        Request::TerminalFile(call) => {
            crate::pty::find_file(service.platform.paths.as_ref(), store, &call.args).map(object)
        }
        Request::WorktreeCreate(call) => {
            let request = &receipt.ok_or_else(internal)?.request;
            let approval = approvals::Request::for_receipt(
                request,
                call.approval
                    .as_ref()
                    .map(|approval| approval.approval_id.as_str()),
            );
            service.with_git_context(store, |context| {
                let created = git::create_worktree_with_approval(
                    context,
                    request,
                    call.args.clone(),
                    Some((service, &approval)),
                );
                match &created {
                    Ok(result) => tracing::info!(
                        worktree = %result.worktree.id,
                        project = %result.worktree.project_id,
                        "worktree created"
                    ),
                    Err(error) => tracing::warn!(code = %error.code, "worktree create failed"),
                }
                git_response(created)
            })
        }
        Request::WorktreeRemove(call) => {
            let request = &receipt.ok_or_else(internal)?.request;
            let approval = approvals::Request::for_receipt(
                request,
                call.approval
                    .as_ref()
                    .map(|approval| approval.approval_id.as_str()),
            );
            service.with_git_context(store, |context| {
                let removed = git::remove_worktree_with_approval(
                    context,
                    request,
                    call.args.clone(),
                    Some((service, &approval)),
                );
                match &removed {
                    Ok(_) => tracing::info!(worktree = %call.args.worktree_id, "worktree removed"),
                    Err(error) => tracing::warn!(
                        worktree = %call.args.worktree_id,
                        code = %error.code,
                        "worktree remove failed"
                    ),
                }
                git_response(removed)
            })
        }
        Request::ProjectList(call) => service.with_git_context(store, |context| {
            let mut listed = if features.create_project {
                crate::projects::list_with_creations(context, call.args)
            } else {
                crate::projects::list_without_creations(context, call.args)
            };
            if let Ok(list) = &mut listed {
                service.mark_paused(&mut list.projects);
            }
            git_response(listed)
        }),
        Request::ProjectPlan(call) => service.with_git_context(store, |context| {
            git_response(
                crate::projects::create::plan(service, context, &call.args).map(|mut result| {
                    if !features.features.project_memory {
                        result.plan.memory_files.clear();
                    }
                    result
                }),
            )
        }),
        Request::ProjectCreate(call) => crate::projects::create::create(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args,
            features.features.strictness,
        )
        .map_err(|cause| creation_refusal(cause, features.features.project_memory)),
        Request::ProjectCreateChooseAccount(call) => crate::projects::create::choose_account(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args,
        )
        .map_err(|cause| creation_refusal(cause, features.features.project_memory)),
        Request::ProjectCreateCancel(call) => crate::projects::create::begin_cancel(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args,
        ),
        Request::ProjectCreationDismiss(call) => {
            crate::projects::create::dismiss(service, store, &call.args)
        }
        Request::ProjectMemoryPreview(call) => {
            project_memory::preview(service, store, principal, &call.args).map(object)
        }
        Request::ProjectMemoryConfirm(call) => {
            project_memory::confirm(service, store, principal, &call.args)?;
            Ok(JsonObject::new())
        }
        Request::ProjectRegister(call) => {
            let request = &receipt.ok_or_else(internal)?.request;
            let register = if features.features.strictness {
                crate::projects::register_with_step
            } else {
                crate::projects::register
            };
            service.with_git_context(store, |context| {
                git_response(register(
                    context,
                    service.platform.paths.as_ref(),
                    request,
                    call.args.clone(),
                ))
            })
        }
        Request::ProjectRemove(call) => {
            let request = &receipt.ok_or_else(internal)?.request;
            let result = service.with_git_context(store, |context| {
                git_response(crate::projects::remove(context, request, call.args.clone()))
            });
            if result.is_ok() {
                service
                    .owner_pages_previews
                    .remove_project(&call.args.project_id);
            }
            result
        }
        Request::SandboxCreate(_) => {
            crate::projects::sandbox::create(service, store, receipt.ok_or_else(internal)?)
        }
        Request::SandboxRemove(call) => crate::projects::sandbox::remove(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args,
        ),
        Request::ProjectSetAgentMode(call) => service.with_git_context(store, |context| {
            git_response(crate::projects::set_agent_mode(
                service, context, principal, &call.args,
            ))
        }),
        Request::RoleSetSandbox(call) => service.trace_control_refusal(
            principal,
            "role.set_sandbox",
            service
                .pty
                .set_role_sandbox(service, store, principal, &call.args)
                .map(object),
        ),
        Request::RoleSetProfile(call) => service
            .pty
            .set_role_profile(service, store, principal, &call.args)
            .map(object),
        Request::RoleApplyPermissionDefault(call) => service
            .pty
            .apply_permission_default(service, store, principal, &call.args)
            .map(object),
        Request::AgentLocalModels(call) => {
            // The agents grant also covers a paired phone. Discovery runs on the core.
            crate::agents::opencode::local::discover(&service.platform, &call.args).map(object)
        }
        Request::AgentClientPrompts(call) => {
            crate::pty::client_prompts(service, store, &call.args).map(object)
        }
        Request::RoleSetControl(call) => service
            .pty
            .set_role_control(service, store, principal, &call.args)
            .map(object),
        Request::AdapterCompactionContext(_)
        | Request::AdapterPromptContext(_)
        | Request::AdapterStopContext(_) => Err(grants::denied(
            principal.set,
            &features.trace.op,
            "capability_required",
        )),
        Request::RoleKeep(call) => {
            let approval = approvals::Request::by_value(
                principal,
                "role.keep",
                &features.args,
                call.approval
                    .as_ref()
                    .map(|approval| approval.approval_id.as_str()),
            )?;
            service
                .pty
                .keep_role(service, store, principal, &call.args, &approval)
                .map(object)
        }
        Request::ControlOverageList(call) => consent::list(store, &call.args).map(object),
        Request::ControlOverageSet(call) => {
            consent::set(service, store, principal, &call.args).map(object)
        }
        Request::AgentStop(call) => service.pty.stop_role(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args,
            call.approval
                .as_ref()
                .map(|approval| approval.approval_id.as_str()),
        ),
        Request::AgentHandoverConfirm(call) => {
            service
                .pty
                .confirm_handover(service, store, receipt.ok_or_else(internal)?, &call.args)
        }
        Request::ProposalSubmit(_)
        | Request::ProposalList(_)
        | Request::ProposalGet(_)
        | Request::ProposalMediaRead(_)
        | Request::ProposalVerdict(_)
        | Request::DecisionAdd(_)
        | Request::DecisionList(_)
        | Request::DecisionWithdraw(_)
        | Request::OwnerPagesImportPreview(_)
        | Request::OwnerPagesImportConfirm(_)
        | Request::OwnerPagesImportCancel(_) => Err(internal()),
        Request::ProjectRunSet(call) => crate::project_run::set(
            service,
            &mut store.lock().expect("store poisoned"),
            principal,
            receipt.ok_or_else(internal)?,
            &call.args,
        ),
        Request::ProjectRunClear(call) => crate::project_run::clear(
            service,
            &mut store.lock().expect("store poisoned"),
            receipt.ok_or_else(internal)?,
            &call.args.project_id,
        ),
        Request::ProjectRunStart(call) => {
            crate::project_run::start(service, store, receipt.ok_or_else(internal)?, &call.args)
        }
        Request::ProjectRunStop(call) => {
            crate::project_run::stop(service, store, receipt.ok_or_else(internal)?, &call.args)
        }
        Request::ProjectAgentsStopAll(call) | Request::ProjectAgentsStartAll(call) => {
            service.pty.project_person_stop(
                service,
                store,
                receipt.ok_or_else(internal)?,
                &call.args.project_id,
                matches!(request, Request::ProjectAgentsStopAll(_)),
            )
        }
        Request::TerminalCreate(request) => service.pty.create(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &request.args,
            features.accounts,
        ),
        Request::TerminalRespawn(call) => service.pty.respawn(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args,
            features.agents,
            features.accounts,
        ),
        Request::TerminalClose(call) => service.pty.close(
            service,
            store,
            receipt.ok_or_else(internal)?,
            &call.args,
            features.agents,
        ),
        Request::TerminalDetach(call) => service
            .pty
            .detach(service, store, (connection, call.args.stream))
            .map(object),
        Request::TerminalResize(call) => service
            .pty
            .resize(service, store, connection, &call.args, principal)
            .map(object),
        Request::TerminalSignal(call) => service
            .pty
            .signal(connection, &call.args, &service.lan.fence, principal)
            .map(object),
        Request::TerminalRename(call) => service
            .pty
            .rename(service, store, &call.args, principal)
            .map(object),
        _ => Err(internal()),
    }
}

fn autostart_result(
    result: Result<Autostart, PlatformError>,
) -> Result<JsonObject, Error<ErrorCode>> {
    let state = match result {
        Ok(Autostart::On) => AutostartState::On,
        Ok(Autostart::Off) => AutostartState::Off,
        Ok(Autostart::NeedsUserApproval) => AutostartState::NeedsUserApproval,
        Ok(Autostart::Unavailable { .. }) | Err(PlatformError::Unsupported { .. }) => {
            AutostartState::Unavailable
        }
        Err(cause @ PlatformError::AutostartWouldStopCore) => {
            return Err(error(
                ErrorCode::Conflict,
                &cause.to_string(),
                false,
                json!({"platform_code": cause.code()}),
            ));
        }
        Err(cause) => {
            let code = match cause {
                PlatformError::Conflict { .. } => ErrorCode::Conflict,
                PlatformError::Timeout { .. } => ErrorCode::Timeout,
                _ => ErrorCode::Internal,
            };
            return Err(error(
                code,
                "Could not read or change start at login",
                code == ErrorCode::Timeout,
                json!({"platform_code": cause.code()}),
            ));
        }
    };
    Ok(object(AutostartStatus { state }))
}

/// Why ADE did not allow the request (control.md 6.3). `None`: it failed in another way.
fn refusal_reason(cause: &Error<ErrorCode>) -> Option<&str> {
    let reason = cause.details.get("reason").and_then(Value::as_str);
    reason.filter(|_| cause.code == ErrorCode::PermissionDenied)
}

pub(super) fn unsupported(op: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::Unsupported,
        "This operation is not implemented yet",
        false,
        json!({"what": op}),
    )
}

fn git_response(result: Result<impl Serialize, Error>) -> Result<JsonObject, Error<ErrorCode>> {
    result.map(object).map_err(module_error)
}

fn creation_refusal(mut cause: Error<ErrorCode>, project_memory: bool) -> Error<ErrorCode> {
    if !project_memory && let Some(Value::Object(plan)) = cause.details.get_mut("plan") {
        plan.remove("memory_files");
    }
    cause
}

fn usage_timestamp(value: &str, pointer: &str) -> Result<i64, Error<ErrorCode>> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|date| date.timestamp_millis())
        .map_err(|_| {
            error(
                ErrorCode::InvalidArgument,
                "Invalid usage timestamp",
                false,
                json!({"pointer": pointer}),
            )
        })
}

pub(crate) fn module_error(cause: Error) -> Error<ErrorCode> {
    let Ok(code) = serde_json::from_value::<ErrorCode>(Value::String(cause.code)) else {
        return internal();
    };
    if code == ErrorCode::Internal && !cause.details.contains_key("incident") {
        return internal();
    }
    Error {
        code,
        message: cause.message,
        retryable: cause.retryable,
        admitted: cause.admitted,
        details: cause.details,
    }
}

#[test]
fn codex_translation_requires_the_exact_sandbox_and_kernel_stamp() {
    use crate::homes::codex_process::{Admission, ProcessStamp, Recorded, admit_report};
    let parent = ProcessStamp {
        pid: 428,
        start: 91,
    };
    let key = ("tab".to_owned(), 3);
    let report = json!({"args": {
        "terminal_id": "tab", "generation": 3, "source": "codex_hook",
        "host": {"pid": 2, "start": 91}
    }});
    let translate = |mut message: Value, peer, binding: Option<&(String, u64)>| {
        let _ = translate_codex_hook(
            &mut message,
            peer,
            binding,
            |k| k == &key,
            |pid| (pid == parent.pid).then_some(2),
        );
        message["args"]["host"]["pid"].as_u64().unwrap() as u32
    };
    for binding in [None, Some(&key)] {
        let pid = translate(report.clone(), Some(parent), binding);
        assert_eq!(pid, parent.pid);
        let recorded = Some(Recorded::Native(parent));
        let host = Some(ProcessStamp { pid, ..parent });
        assert_eq!(
            admit_report(recorded, Some(parent), host),
            Admission::Admitted
        );
        assert_eq!(admit_report(recorded, None, host), Admission::Dropped);
        assert_eq!(translate(report.clone(), None, binding), 2);
        let stale = ProcessStamp {
            start: 92,
            ..parent
        };
        assert_eq!(translate(report.clone(), Some(stale), binding), 2);
        let mut wrong = report.clone();
        wrong["args"]["host"]["pid"] = json!(8);
        assert_eq!(translate(wrong, Some(parent), binding), 8);
    }
    assert_eq!(
        translate(report.clone(), Some(parent), Some(&("other".into(), 3))),
        2
    );
    let mut stale = report;
    stale["args"]["generation"] = json!(2);
    assert_eq!(translate(stale, Some(parent), None), 2);
}
