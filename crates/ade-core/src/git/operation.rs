use std::ffi::OsString;
use std::path::Path;

use ade_platform::{CanonicalPath, FileId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{json, to_value};
use uuid::Uuid;

use crate::store::{
    Admission, Change, Completion, Millis, OperationLookup, OperationProgress, OperationRecord,
    OperationRequest, OperationScope, OperationTarget, WorktreeRecord, hash_arguments,
};
use crate::wire::JsonObject;
use crate::wire::common::{AuthScheme, Operation, OperationOutcome, Principal, PrincipalKind};
use crate::wire::projects::ProjectSummary;
use crate::wire::terminals::Survivors;
use crate::wire::worktrees::{BranchMode, Evidence, RemovedBy, Worktree};

use super::registry::view;
use super::runner::CommandResult;
use super::{Error, GitContext, SubscriptionData, error, internal, now, store_error, timestamp};

pub(super) const UNLOCK_OPERATION: &str = "worktree.unlock";
/// The Git steps that put a half-removed checkout back before its removal is judged (§4.4.9).
pub(super) const MEND_OPERATION: &str = "worktree.mend";
/// The Git substeps of a new project (`init`, `commit`) are Git steps too (core IPC 15.5).
pub(crate) const CREATE_PROJECT_OPERATION: &str = "project.create";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct CreatePlan {
    pub branch: String,
    pub mode: BranchMode,
    pub commit: String,
    pub verified: Option<CheckoutIdentity>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CheckoutIdentity {
    pub path: CanonicalPath,
    pub file_id: FileId,
    pub admin_dir: CanonicalPath,
    pub branch: Option<String>,
    pub head: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct RemovalRepositoryIdentity {
    pub path: CanonicalPath,
    pub file_id: FileId,
    pub common_dir: CanonicalPath,
    pub common_dir_file_id: FileId,
}

impl From<&crate::store::ProjectRecord> for RemovalRepositoryIdentity {
    fn from(project: &crate::store::ProjectRecord) -> Self {
        Self {
            path: project.canonical_path.clone(),
            file_id: project.file_id.clone(),
            common_dir: project.common_dir.clone(),
            common_dir_file_id: project.common_dir_file_id.clone(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct RemovePlan {
    pub evidence: Evidence,
    pub repository: RemovalRepositoryIdentity,
    pub recorded: CheckoutIdentity,
    pub branch_tip: Option<String>,
    pub delete_branch: bool,
    pub default_branch: Option<String>,
    pub prior_failure: Option<Error>,
    pub branch_deleted: bool,
    /// Absent from the receipts of earlier versions.
    #[serde(default)]
    pub record: RemovalRecord,
}

/// What the history says of a removal, and what its finish needs when it is cut off (§4.4.9).
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct RemovalRecord {
    pub by: Option<RemovedBy>,
    pub task_ids: Vec<String>,
    pub freed_bytes: Option<u64>,
    /// The build and dependency folders that the last check let go.
    pub build_folders: Vec<String>,
    /// When the folder was made, noted before Git starts: the one proof that Git cannot delete with
    /// the files (§4.1). Absent from earlier receipts and where the file system keeps no such time.
    pub made_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct UnlockPlan {
    pub reason: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Effect {
    Create(CreatePlan),
    Remove(Box<RemovePlan>),
    Unlock(UnlockPlan),
    /// It leaves the row as it is, however it ends.
    Mend {},
    /// The row of a refused creation goes. Admitted and finished at once, so none is ever settled.
    Forget {},
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Launch {
    pub tag: String,
    pub cwd: CanonicalPath,
    pub boot: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Plan {
    #[serde(flatten)]
    pub effect: Effect,
    pub sequence: u64,
    pub launch: Option<Launch>,
}

pub(super) struct Pending {
    pub row: WorktreeRecord,
    pub request: OperationRequest,
    pub progress: OperationProgress,
    pub plan: Plan,
    created_at: Millis,
}

pub(crate) type Approval<'a> = (
    &'a std::sync::Arc<crate::supervisor::Service>,
    &'a crate::control::approvals::Request,
);
type AdmissionApproval<'a> = (Approval<'a>, crate::control::approvals::Terms);

impl Pending {
    pub fn new(
        request: &OperationRequest,
        row: WorktreeRecord,
        phase: &str,
        effect: Effect,
    ) -> Result<Self, Error> {
        let mut request = request.clone();
        request.scope.project_id = Some(row.project_id.clone());
        request.scope.task.clone_from(&row.task);
        request.target = Some(OperationTarget {
            kind: "worktree".into(),
            id: row.id.clone(),
        });
        let plan = Plan {
            effect,
            sequence: 0,
            launch: None,
        };
        let progress = OperationProgress {
            phase: Some(phase.into()),
            plan: Some(object(&plan)?),
            trees: Vec::new(),
            unit_kind: None,
            survivors: Survivors::None,
        };
        Ok(Self {
            row,
            request,
            progress,
            plan,
            created_at: now(),
        })
    }

    pub fn from_record(row: WorktreeRecord, record: &OperationRecord) -> Result<Self, Error> {
        let plan = plan_of(record)?;
        Ok(Self {
            row,
            request: record.request.clone(),
            progress: record.progress.clone(),
            plan,
            created_at: record.created_at,
        })
    }

    pub fn admit<T: DeserializeOwned>(
        &self,
        context: &GitContext<'_>,
        entity: Option<Change<'_>>,
    ) -> Result<Option<T>, Error> {
        self.admit_with_approval(context, entity, None)
    }

    pub fn admit_with_approval<T: DeserializeOwned>(
        &self,
        context: &GitContext<'_>,
        entity: Option<Change<'_>>,
        approval: Option<AdmissionApproval<'_>>,
    ) -> Result<Option<T>, Error> {
        self.admit_changes(context, entity.as_slice(), None, approval)
    }

    /// Admit an operation that has no step left to do and store its success with its changes, in
    /// one transaction.
    pub fn complete_at_once<T: Serialize + DeserializeOwned>(
        &self,
        context: &GitContext<'_>,
        changes: &[Change<'_>],
        result: T,
        approval: Option<AdmissionApproval<'_>>,
    ) -> Result<T, Error> {
        let completion = Completion::Succeeded(object(&result)?);
        let replay = self.admit_changes(context, changes, Some(&completion), approval)?;
        Ok(replay.unwrap_or(result))
    }

    fn admit_changes<T: DeserializeOwned>(
        &self,
        context: &GitContext<'_>,
        changes: &[Change<'_>],
        completion: Option<&Completion>,
        approval: Option<AdmissionApproval<'_>>,
    ) -> Result<Option<T>, Error> {
        let before = changes
            .first()
            .and_then(|_| summary(context, &self.row.project_id));
        let mut store = context.store()?;
        let checked = approval
            .map(|((service, request), terms)| {
                service
                    .approvals
                    .check(service, &store, request, terms)
                    .map(|checked| (service, checked))
                    .map_err(|cause| Error {
                        code: serde_json::to_value(cause.code)
                            .expect("code serializes")
                            .as_str()
                            .expect("code name")
                            .into(),
                        message: cause.message,
                        details: cause.details,
                        retryable: cause.retryable,
                        admitted: cause.admitted,
                    })
            })
            .transpose()?;
        let admission = store
            .admit_operation(
                &self.request,
                &self.progress,
                self.created_at,
                changes,
                completion,
            )
            .map_err(store_error)?;
        if matches!(admission, Admission::Admitted)
            && let Some((service, checked)) = checked
        {
            service.approvals.consume(service, &checked);
        }
        drop(store);
        match admission {
            Admission::Admitted => {
                for change in changes {
                    match change {
                        Change::RemoveWorktree(_) => publish_removed(context, &self.row),
                        _ => {
                            publish_worktree(context, *change, self.request.op == "worktree.create")
                        }
                    }
                }
                if !changes.is_empty() {
                    publish_summary(context, &self.row.project_id, before);
                }
                self.publish(context, self.created_at, completion);
                Ok(None)
            }
            Admission::Replay(record) => replay(&record, &self.request).map(Some),
            Admission::Expired => Err(expired()),
            Admission::Future => Err(future()),
            Admission::Conflict => Err(id_conflict(&self.request)),
            Admission::Revoked => Err(revoked()),
        }
    }

    pub fn set_phase(&mut self, context: &GitContext<'_>, phase: &str) -> Result<(), Error> {
        self.progress.phase = Some(phase.into());
        self.commit(context, None, None)
    }

    pub fn clear_launch(&mut self) {
        self.plan.launch = None;
        self.progress.trees.clear();
        self.progress.unit_kind = None;
        self.progress.survivors = Survivors::None;
    }

    pub fn launch(
        &mut self,
        context: &GitContext<'_>,
        phase: &str,
        cwd: &CanonicalPath,
    ) -> Result<(), Error> {
        self.plan.sequence += 1;
        let tag = format!("git:{}:{}", self.request.op_id, self.plan.sequence);
        self.plan.launch = Some(Launch {
            tag,
            cwd: cwd.clone(),
            boot: context.runner.platform.processes.boot_id().as_str().into(),
        });
        self.progress.trees.clear();
        self.progress.unit_kind = Some(context.runner.unit_kind()?);
        self.progress.phase = Some(phase.into());
        self.commit(context, None, None)
    }

    pub fn spawn(
        &mut self,
        context: &GitContext<'_>,
        cwd: &Path,
        args: &[OsString],
    ) -> Result<Vec<u8>, Error> {
        let tag = self.plan.launch.as_ref().ok_or_else(internal)?.tag.clone();
        let CommandResult { result, possible } = context.runner.mutate(cwd, args, tag, |tree| {
            self.progress
                .trees
                .push(tree.record().map_err(super::platform_error)?);
            self.commit_record(context)
        });
        self.progress.survivors = if possible {
            Survivors::Possible
        } else {
            Survivors::None
        };
        if !possible {
            self.clear_launch();
        }
        result.and_then(super::GitOutput::checked)
    }

    pub fn finish<T: Serialize>(
        &mut self,
        context: &GitContext<'_>,
        change: Change<'_>,
        result: Result<T, Error>,
    ) -> Result<T, Error> {
        let result = result.map_err(|mut failure| {
            failure.admitted = true;
            failure
        });
        let completion = match &result {
            Ok(value) => Completion::Succeeded(object(value)?),
            Err(failure) => Completion::Failed(failure.clone()),
        };
        self.commit(context, Some(&completion), Some(change))?;
        result
    }

    pub fn fail_with_survivors<T: Serialize>(
        &mut self,
        context: &GitContext<'_>,
        failure: Error,
    ) -> Result<T, Error> {
        let (row, failure) = self.survivor_row(failure);
        self.finish(context, Change::PutWorktree(&row), Err(failure))
    }

    pub fn survivor_row(&self, failure: Error) -> (WorktreeRecord, Error) {
        let mut failure = self.settlement_error(failure);
        failure.admitted = true;
        failure
            .details
            .insert("survivors".into(), json!("possible"));
        let mut row = self.row.clone();
        row.prior_state = row.prior_state.or(Some(row.state));
        row.state = crate::wire::worktrees::State::Failed;
        row.failure = Some(failure.clone());
        row.updated_at = now();
        (row, failure)
    }

    pub fn settlement_error(&self, mut failure: Error) -> Error {
        if let Some(phase) = &self.progress.phase {
            failure.details.insert("phase".into(), json!(phase));
        }
        failure
    }

    fn commit_record(&self, context: &GitContext<'_>) -> Result<(), Error> {
        context
            .store()?
            .update_operation(self.request.op_id, &self.progress, None, now(), &[])
            .map_err(store_error)
    }

    fn commit(
        &mut self,
        context: &GitContext<'_>,
        completion: Option<&Completion>,
        change: Option<Change<'_>>,
    ) -> Result<(), Error> {
        self.progress.plan = Some(object(&self.plan)?);
        let before = change
            .as_ref()
            .and_then(|_| summary(context, &self.row.project_id));
        let at = now();
        let updated = context.store()?.update_operation(
            self.request.op_id,
            &self.progress,
            completion,
            at,
            change.as_slice(),
        );
        updated.map_err(|failure| {
            let mut failure = store_error(failure);
            failure.admitted = true;
            failure
        })?;
        if let Some(change) = change {
            match change {
                Change::RemoveWorktree(_) => publish_removed(context, &self.row),
                _ => publish_worktree(context, change, false),
            }
            publish_summary(context, &self.row.project_id, before);
        }
        self.publish(context, at, completion);
        Ok(())
    }

    fn publish(&self, context: &GitContext<'_>, at: Millis, completion: Option<&Completion>) {
        if crate::ipc::is_internal(&self.request.op) {
            return;
        }
        let outcome = match completion {
            None => OperationOutcome::Running,
            Some(Completion::Succeeded(result)) => OperationOutcome::Succeeded {
                result: result.clone(),
            },
            Some(Completion::Failed(error)) => OperationOutcome::Failed {
                error: error.clone(),
            },
        };
        (context.publish)(SubscriptionData::OperationUpdated {
            operation: Operation {
                op_id: self.request.op_id.to_string(),
                op: self.request.op.clone(),
                outcome,
                phase: self.progress.phase.clone(),
                created_at: timestamp(self.created_at),
                updated_at: timestamp(at.max(self.created_at)),
            },
        });
    }
}

pub(super) fn lookup<T: DeserializeOwned>(
    context: &GitContext<'_>,
    request: &OperationRequest,
) -> Result<Option<T>, Error> {
    match context
        .store()?
        .operation(request.op_id, now())
        .map_err(store_error)?
    {
        OperationLookup::Missing => Ok(None),
        OperationLookup::Expired => Err(expired()),
        OperationLookup::Future => Err(future()),
        OperationLookup::Found(record) => replay(&record, request).map(Some),
    }
}

fn replay<T: DeserializeOwned>(
    record: &OperationRecord,
    request: &OperationRequest,
) -> Result<T, Error> {
    crate::ipc::authorize_receipt(&request.principal, &request.op, record).map_err(|failure| {
        error(
            "permission_denied",
            &failure.message,
            json!(failure.details),
        )
    })?;
    if record.request.op != request.op || record.request.args_hash != request.args_hash {
        return Err(id_conflict(request));
    }
    match &record.finished {
        Some((_, Completion::Succeeded(value))) => {
            serde_json::from_value(value.clone().into()).map_err(|_| internal())
        }
        Some((_, Completion::Failed(failure))) => Err(failure.clone()),
        None => {
            let mut failure = error("op_in_progress", "Operation is still running", json!({}));
            failure.admitted = true;
            Err(failure)
        }
    }
}

fn expired() -> Error {
    error(
        "op_id_expired",
        "Operation id is outside the receipt window",
        json!({}),
    )
}

fn revoked() -> Error {
    error(
        "capability_revoked",
        "This device was disconnected",
        json!({}),
    )
}

fn future() -> Error {
    error(
        "invalid_argument",
        "Operation id is too far in the future",
        json!({"pointer": "/op_id"}),
    )
}

fn id_conflict(request: &OperationRequest) -> Error {
    error(
        "op_id_conflict",
        "Operation id was used for another request",
        json!({"op": request.op}),
    )
}

/// A request of the core itself. It is the owner's, whoever made the folder: a device revoked since
/// then cannot refuse it (core IPC §4.7).
pub(super) fn own_request(
    context: &GitContext<'_>,
    op: &str,
    args: &impl Serialize,
) -> Result<OperationRequest, Error> {
    Ok(OperationRequest {
        op_id: Uuid::now_v7(),
        op: op.into(),
        args_hash: hash_arguments(&object(args)?).map_err(store_error)?,
        target: None,
        scope: OperationScope::default(),
        principal: Principal {
            kind: PrincipalKind::Owner,
            via: AuthScheme::Peer,
            role_id: None,
            project_id: None,
            generation: None,
            device_id: None,
            set: None,
            session: None,
        },
        core_instance: context.core_instance.into(),
    })
}

pub(super) fn plan_of(record: &OperationRecord) -> Result<Plan, Error> {
    let plan = record.progress.plan.clone().ok_or_else(internal)?;
    serde_json::from_value(plan.into()).map_err(|_| internal())
}

pub(super) fn is_git_operation(op: &str) -> bool {
    matches!(
        op,
        "worktree.create"
            | "worktree.remove"
            | UNLOCK_OPERATION
            | MEND_OPERATION
            | CREATE_PROJECT_OPERATION
    )
}

fn object(value: &impl Serialize) -> Result<JsonObject, Error> {
    to_value(value)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .ok_or_else(internal)
}

pub(super) fn publish_worktree(context: &GitContext<'_>, change: Change<'_>, added: bool) {
    match change {
        Change::PutWorktree(row) => {
            let holders = super::project_holders(context, &row.project_id)
                .ok()
                .and_then(|mut map| map.remove(&row.id))
                .unwrap_or_default();
            let pinned_at = context
                .store()
                .ok()
                .and_then(|store| store.worktree_pin(&row.id).ok())
                .flatten();
            publish_row(context, view(row, holders, pinned_at), added);
        }
        Change::RemoveWorktree(id) => {
            // Deletion events are published by the caller, which still has the row's scope.
            let _ = id;
        }
        _ => {}
    }
}

/// The project's summary, read before a worktree change; none if the project
/// cannot be read, in which case the change publishes the summary it finds.
pub(super) fn summary(context: &GitContext<'_>, project_id: &str) -> Option<ProjectSummary> {
    crate::projects::current(context, project_id)
        .ok()
        .map(|project| project.summary)
}

/// `project.updated` with the fresh summary when a worktree change, or a
/// reconciliation by `worktree.list`, altered the counts the rail and the
/// project header show (§7.1).
pub(super) fn publish_summary(
    context: &GitContext<'_>,
    project_id: &str,
    before: Option<ProjectSummary>,
) {
    let Ok(project) = crate::projects::current(context, project_id) else {
        return;
    };
    if before.as_ref() != Some(&project.summary) {
        (context.publish)(SubscriptionData::ProjectUpdated { project });
    }
}

fn publish_row(context: &GitContext<'_>, worktree: Worktree, added: bool) {
    (context.publish)(if added {
        SubscriptionData::WorktreeAdded { worktree }
    } else {
        SubscriptionData::WorktreeUpdated { worktree }
    });
}

pub(super) fn publish_removed(context: &GitContext<'_>, row: &WorktreeRecord) {
    (context.publish)(SubscriptionData::WorktreeRemoved {
        worktree_id: row.id.clone(),
        project_id: row.project_id.clone(),
    });
}
