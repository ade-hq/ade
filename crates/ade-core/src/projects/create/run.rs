//! `project.create` and `project.create_choose_account` (projects.md 2.2, 2.3, 5 and 7): the
//! checks before admission, the steps with their journal, failure and the final transaction.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use uuid::Uuid;

use crate::git::{CommandResult, GitContext, GitOutput, read_isolated};
use crate::ipc::{Receipt, internal as ipc_internal, module_error};
use crate::store::{
    Change, Completion, CreationRecord, EndReason, OperationLookup, OperationProgress,
    OperationRequest, OperationTarget, Store, StoreError, Substep, UnitKind,
};
use crate::supervisor::{Service, now};
use crate::wire::JsonObject;
use crate::wire::accounts::{AccountBinding, ResolvedBy};
use crate::wire::agents::{AdapterCwd, AdapterRole, AdapterRoleState, RoleName, StartArgs};
use crate::wire::common::{Error, ErrorCode};
use crate::wire::events::SubscriptionData;
use crate::wire::projects::{
    CreateArgs, CreatePlan, CreateRequestArgs, CreateStart, CreationFailure, CreationKind,
    CreationNext, CreationResult, CreationState, CreationStepName, PlanArgs, PlanFound,
    PlanProblem, PlanWriteKind, PlanWriteState, RegisterArgs, RegisterOutcome,
};

use super::super::{error, internal, lock, register_for_creation, store_error};
use super::clone::{self, Evidence};
use super::plan::{self, Input};
use super::{
    CreationBinding, FALLBACK_EMAIL, FALLBACK_NAME, INITIAL_COMMIT, TRAILER, cancelled,
    child_request, fault, plain, publish_added, publish_operation, publish_updated, step_text,
};

type SharedStore = Arc<Mutex<Store>>;

/// How a request reaches `run`.
enum Entry<'a> {
    New {
        args: &'a CreateArgs,
        plan_hash: &'a str,
        /// The connection knows the steps of strictness.md.
        steps: bool,
    },
    Continue {
        creation_id: &'a str,
        plan_hash: &'a str,
    },
    Choose {
        creation_id: &'a str,
        key: &'a str,
        account_id: &'a str,
        plan_hash: &'a str,
    },
}

/// `project.create`.
pub(crate) fn create(
    service: &Arc<Service>,
    store: &SharedStore,
    receipt: &Receipt,
    args: &CreateRequestArgs,
    steps: bool,
) -> Result<JsonObject, Error<ErrorCode>> {
    let entry = match args {
        CreateRequestArgs::New { args, plan_hash } => Entry::New {
            args,
            plan_hash,
            steps,
        },
        CreateRequestArgs::Continue {
            creation_id,
            plan_hash,
        } => Entry::Continue {
            creation_id,
            plan_hash,
        },
    };
    run(service, store, receipt, &entry)
}

/// `project.create_choose_account`.
pub(crate) fn choose_account(
    service: &Arc<Service>,
    store: &SharedStore,
    receipt: &Receipt,
    args: &crate::wire::projects::ChooseAccountArgs,
) -> Result<JsonObject, Error<ErrorCode>> {
    run(
        service,
        store,
        receipt,
        &Entry::Choose {
            creation_id: &args.creation_id,
            key: &args.key,
            account_id: &args.account_id,
            plan_hash: &args.plan_hash,
        },
    )
}

fn run(
    service: &Arc<Service>,
    store: &SharedStore,
    receipt: &Receipt,
    entry: &Entry<'_>,
) -> Result<JsonObject, Error<ErrorCode>> {
    // One creation at a time: the checks and the admission are inside this lock (projects.md 2.2).
    let _creating = service.creation_lock.lock().map_err(|_| ipc_internal())?;
    {
        let guard = store.lock().map_err(|_| ipc_internal())?;
        if let Some(result) = receipt.check(&*guard)? {
            return Ok(result);
        }
    }
    service
        .with_git_context(store, |context| {
            checked_run(service, store, context, receipt, entry)
        })
        .map_err(module_error)
}

fn checked_run(
    service: &Arc<Service>,
    store: &SharedStore,
    context: &GitContext<'_>,
    receipt: &Receipt,
    entry: &Entry<'_>,
) -> Result<JsonObject, Error> {
    // A survivor flag the processes now prove clear is cleared first, so a continue is not
    // refused for a Git process that has ended (core IPC 4.4.8, 4.5.10).
    let (input, supplied, kind) = match entry {
        Entry::New {
            args,
            plan_hash,
            steps,
        } => (
            Input::from_request(
                context,
                &PlanArgs::New {
                    args: (*args).clone(),
                },
            )?,
            *plan_hash,
            Kind::New { steps: *steps },
        ),
        Entry::Continue {
            creation_id,
            plan_hash,
        } => {
            super::settle::clear_survivors(service, store, creation_id);
            (
                Input::from_request(
                    context,
                    &PlanArgs::Continue {
                        creation_id: (*creation_id).to_owned(),
                        choose: None,
                    },
                )?,
                *plan_hash,
                Kind::Continue,
            )
        }
        Entry::Choose {
            creation_id,
            key,
            account_id,
            plan_hash,
        } => (
            Input::from_request(
                context,
                &PlanArgs::Continue {
                    creation_id: (*creation_id).to_owned(),
                    choose: Some(crate::wire::projects::ChooseAccount {
                        key: (*key).to_owned(),
                        account_id: (*account_id).to_owned(),
                    }),
                },
            )?,
            *plan_hash,
            Kind::Choose((*key).to_owned()),
        ),
    };
    let plan = plan::build(service, context, &input)?;
    let hash = plan::plan_hash(&plan)?;
    if let Some(problem) = plan.problems.first() {
        return Err(refusal(problem, &plan, &hash));
    }
    if hash != supplied {
        return Err(plan_changed(&plan, &hash));
    }
    let mut run = match Run::admit(service, store, context, receipt, input, plan, hash, &kind)? {
        Admit::Running(run) => run,
        Admit::Replay(result) => return Ok(result),
    };
    let outcome = run.steps();
    run.settle(outcome)
}

enum Kind {
    New { steps: bool },
    Continue,
    Choose(String),
}

fn refusal(problem: &PlanProblem, plan: &CreatePlan, hash: &str) -> Error {
    let message = match problem.code.as_str() {
        "project_key_taken" => "A project already uses this key",
        "path_outside_root" => "The folder is outside the projects root",
        "path_not_found" => "The folder was not found",
        "not_a_repository" => "The folder is not a Git repository",
        "not_main_worktree" => "The folder is not the main checkout of its repository",
        "already_exists" => "This repository is already registered",
        "registered_before" => "This repository was registered before",
        "folder_not_empty" => "The folder is not empty",
        "folder_taken" => "A file or a link is at the folder",
        "creation_in_progress" => "Another creation holds this project",
        "git_failed"
            if problem.details.get("reason").and_then(Value::as_str)
                == Some("git_config_unreadable") =>
        {
            "Git could not read your settings"
        }
        "unavailable" => "Git is unavailable",
        "no_account" => "No account for the role",
        "account_unusable" => "The account cannot be used",
        "client_not_installed" => "The client is not installed",
        _ => "Invalid project argument",
    };
    let mut failure = error(
        &problem.code,
        message,
        Value::Object(problem.details.clone()),
    );
    failure.retryable = problem.code == "creation_in_progress";
    attach(&mut failure, plan, hash);
    failure
}

fn plan_changed(plan: &CreatePlan, hash: &str) -> Error {
    let mut failure = error(
        "plan_changed",
        "The plan changed since you approved it",
        json!({}),
    );
    attach(&mut failure, plan, hash);
    failure
}

fn attach(failure: &mut Error, plan: &CreatePlan, hash: &str) {
    if let Ok(value) = serde_json::to_value(plan) {
        failure.details.insert("plan".into(), value);
    }
    failure.details.insert("plan_hash".into(), json!(hash));
}

/// Why a creation stopped before its final transaction.
pub(super) enum Stop {
    Failed {
        step: CreationStepName,
        error: Error,
        next: Vec<CreationNext>,
    },
    Cancelled {
        step: CreationStepName,
    },
    Broken(Error),
}

type Outcome<T> = Result<T, Stop>;

fn broken(failure: Error) -> Stop {
    Stop::Broken(failure)
}

fn memory_project_changed(project_id: &str) -> Error {
    error(
        "conflict",
        "The new project moved or was removed",
        json!({"project_id": project_id}),
    )
}

/// The admission's answer: a run, or the stored result of the request admitted first.
enum Admit<'a, 'c> {
    Running(Box<Run<'a, 'c>>),
    Replay(JsonObject),
}

struct Run<'a, 'c> {
    service: &'a Arc<Service>,
    store: &'a SharedStore,
    context: &'a GitContext<'c>,
    request: OperationRequest,
    record: CreationRecord,
    progress: OperationProgress,
    sequence: u64,
}

impl<'a, 'c> Run<'a, 'c> {
    /// Admission: the operation row and the creation row in one transaction (projects.md 2.2).
    #[allow(clippy::too_many_arguments)]
    fn admit(
        service: &'a Arc<Service>,
        store: &'a SharedStore,
        context: &'a GitContext<'c>,
        receipt: &Receipt,
        input: Input,
        plan: CreatePlan,
        hash: String,
        kind: &Kind,
    ) -> Result<Admit<'a, 'c>, Error> {
        let at = now();
        let op_id = receipt.request.op_id;
        let mut changes_for_choice: Option<(String, AccountBinding)> = None;
        let continuing = input.record.is_some();
        let record = match input.record {
            None => CreationRecord {
                id: op_id.to_string(),
                op_id: op_id.to_string(),
                key: input.args.key.clone(),
                name: plan.name.clone(),
                kind: plan.kind,
                path: plan.target.display.clone(),
                canonical_path: plan.target.canonical.clone(),
                agent_mode: input.args.agent_mode,
                plan,
                plan_hash: hash,
                args: Some(input.args),
                steps: crate::store::Journal {
                    usual: matches!(kind, Kind::New { steps: true }),
                    ..crate::store::Journal::default()
                },
                project_id: None,
                state: CreationState::Running,
                failure: None,
                left_paths: Vec::new(),
                created_at: at,
                updated_at: at,
                dismissed_at: None,
            },
            Some(mut record) => {
                record.op_id = op_id.to_string();
                record.state = CreationState::Running;
                record.failure = None;
                record.plan = plan;
                record.plan_hash = hash;
                record.args = Some(input.args);
                record.updated_at = at;
                if let Kind::Choose(key) = kind {
                    // The start of this role was never admitted: a new child, on the new account
                    // (projects.md 7.3).
                    record.steps.children.remove(&format!("start:{key}"));
                    record.steps.substeps.remove(&format!("start:{key}"));
                    if let Some(role_id) = record.steps.roles.get(key)
                        && let Some(role) = record.plan.roles.iter().find(|role| &role.key == key)
                        && let Some(account_id) = &role.account_id
                    {
                        changes_for_choice = Some((
                            role_id.clone(),
                            AccountBinding {
                                client: role.client,
                                account_id: account_id.clone(),
                                resolved_by: ResolvedBy::Explicit,
                            },
                        ));
                    }
                }
                record
            }
        };
        let mut request = receipt.request.clone();
        request.target = Some(OperationTarget {
            kind: "creation".into(),
            id: record.id.clone(),
        });
        request.scope.project_id = record.project_id.clone();
        let progress = OperationProgress {
            phase: Some("admitted".into()),
            plan: None,
            trees: Vec::new(),
            unit_kind: None,
            survivors: crate::wire::terminals::Survivors::None,
        };
        let mut changes = vec![Change::PutCreation(&record)];
        if let Some((role, binding)) = &changes_for_choice {
            // The person names another account for a role that could not start.
            changes.push(Change::ChooseRoleAccount { role, binding });
        }
        if continuing {
            // Test build only: a cancel can commit between the plan and this admission.
            fault::point("before_admit");
        }
        {
            let mut guard = lock(store)?;
            if continuing {
                // The state is read again in the transaction that admits: a cancel that committed
                // since the plan was built is never overwritten (projects.md 7.4).
                let fresh = guard
                    .creation(&record.id)
                    .map_err(store_error)?
                    .ok_or_else(|| internal("The creation is missing"))?;
                // A project removed since the plan fails the creation for good: the failure the
                // removal recorded is never overwritten (core IPC 15.5).
                let removed = match &fresh.project_id {
                    Some(project) => guard
                        .project(project)
                        .map_err(store_error)?
                        .is_none_or(|row| row.removed_at.is_some()),
                    None => false,
                };
                if removed && let Some(failure) = &fresh.failure {
                    let mut refusal = failure.error.clone();
                    refusal.admitted = false;
                    return Err(refusal);
                }
                let read = Input::continuing(fresh, None, BTreeSet::new())?;
                // The person can have removed or started the saved role since the plan: its choice
                // is then refused as the plan refuses it, before the admission writes anything.
                if let (Kind::Choose(key), Some(mut current)) = (kind, read.record)
                    && guard
                        .settle_unneeded_start(&mut current, key)
                        .map_err(store_error)?
                {
                    return Err(plan::invalid("/choose/key", "no_such_start"));
                }
            }
            let admitted = Receipt {
                request: request.clone(),
            }
            .admit(&mut guard, &progress, &changes)
            .map_err(plain)?;
            if let Some(result) = admitted {
                // Another request with this id was admitted first: its answer is ours.
                return Ok(Admit::Replay(result));
            }
        }
        if matches!(kind, Kind::New { .. }) {
            publish_added(service, &record);
        } else {
            publish_updated(service, &record);
        }
        if matches!(kind, Kind::Choose(_)) {
            // The choice is admitted and the start has not been sent (projects.md 7.3).
            fault::point("choice_admitted");
        }
        Ok(Admit::Running(Box::new(Self {
            service,
            store,
            context,
            request,
            record,
            progress,
            sequence: 0,
        })))
    }

    fn steps(&mut self) -> Outcome<()> {
        self.folder()?;
        self.repository()?;
        self.register()?;
        self.roles()?;
        self.memory()?;
        self.start()?;
        Ok(())
    }

    // The journal -------------------------------------------------------------------------------

    /// Persist the journal with the operation's phase, and the changes that belong to the same
    /// transaction, unless a cancel has committed (projects.md 7.4).
    fn persist(&mut self, step: CreationStepName, extra: &[Change<'_>]) -> Outcome<()> {
        self.persist_record(step, extra, None)
    }

    fn persist_record(
        &mut self,
        step: CreationStepName,
        extra: &[Change<'_>],
        mut staged: Option<CreationRecord>,
    ) -> Outcome<()> {
        let at = now();
        {
            let mut guard = lock(self.store).map_err(broken)?;
            let current = guard
                .creation(&self.record.id)
                .map_err(store_error)
                .map_err(broken)?;
            match current.as_ref().map(|row| row.state) {
                Some(CreationState::Running) => {}
                Some(CreationState::Cancelling) => return Err(Stop::Cancelled { step }),
                Some(CreationState::Failed)
                    if step == CreationStepName::Roles
                        && !self.record.plan.memory_files.is_empty()
                        && let Some(failure) =
                            current.as_ref().and_then(|row| row.failure.as_ref())
                        && failure.error.details.get("removed") == Some(&Value::Bool(true)) =>
                {
                    return Err(Self::failed(step, failure.error.clone()));
                }
                _ => return Err(broken(internal("The creation is no longer running"))),
            }
            let record = staged.as_mut().unwrap_or(&mut self.record);
            record.updated_at = at;
            self.progress.phase = Some(step_text(step));
            let mut changes = vec![Change::PutCreation(record)];
            changes.extend_from_slice(extra);
            guard
                .update_operation(self.request.op_id, &self.progress, None, at, &changes)
                .map_err(|cause| match cause {
                    StoreError::CreationProjectChanged { project_id } => {
                        Self::failed(step, memory_project_changed(&project_id))
                    }
                    cause => broken(store_error(cause)),
                })?;
        }
        if let Some(record) = staged {
            self.record = record;
        }
        publish_updated(self.service, &self.record);
        Ok(())
    }

    fn reload(&mut self) -> Outcome<()> {
        let guard = lock(self.store).map_err(broken)?;
        self.record = guard
            .creation(&self.record.id)
            .map_err(store_error)
            .map_err(broken)?
            .ok_or_else(|| broken(internal("The creation is missing")))?;
        Ok(())
    }

    fn enter(&mut self, substep: &str, step: CreationStepName) -> Outcome<()> {
        self.record
            .steps
            .substeps
            .entry(substep.to_owned())
            .or_insert(Substep::Entered);
        self.persist(step, &[])
    }

    fn done(&mut self, substep: &str, step: CreationStepName) -> Outcome<()> {
        self.record
            .steps
            .substeps
            .insert(substep.to_owned(), Substep::Done);
        self.persist(step, &[])
    }

    fn failed(step: CreationStepName, error: Error) -> Stop {
        let next = next_for(step, &error);
        Stop::Failed { step, error, next }
    }

    // Steps -------------------------------------------------------------------------------------

    fn folder(&mut self) -> Outcome<()> {
        if self.record.kind == CreationKind::Folder {
            return Ok(());
        }
        let step = CreationStepName::Folder;
        if self.record.plan.root_missing && !self.record.steps.done("root") {
            self.enter("root", step)?;
            fault::point("root_entered");
            let root = PathBuf::from(&self.record.plan.root.display);
            create_dir(&root).map_err(|failure| Self::failed(step, failure))?;
            self.done("root", step)?;
        }
        if !self.record.steps.done("dir") {
            self.enter("dir", step)?;
            let target = PathBuf::from(&self.record.plan.target.display);
            match fs::create_dir(&target) {
                Ok(()) => {}
                // The plan, made under this lock, found it empty or this creation's own.
                Err(cause) if cause.kind() == ErrorKind::AlreadyExists => {
                    let empty =
                        fs::read_dir(&target).is_ok_and(|mut entries| entries.next().is_none());
                    if !empty && self.record.plan.found != PlanFound::OwnLeftover {
                        return Err(Self::failed(
                            step,
                            error(
                                "folder_not_empty",
                                "The folder is not empty",
                                json!({"path": target}),
                            ),
                        ));
                    }
                }
                Err(cause) => return Err(Self::failed(step, os_error(&cause))),
            }
            self.done("dir", step)?;
        }
        Ok(())
    }

    fn write_done(&self, what: PlanWriteKind) -> bool {
        self.record
            .plan
            .writes
            .iter()
            .any(|write| write.what == what && write.state == PlanWriteState::Done)
    }

    fn repository(&mut self) -> Outcome<()> {
        match self.record.kind {
            CreationKind::Folder => return Ok(()),
            CreationKind::Clone => return self.clone_repository(),
            CreationKind::New => {}
        }
        let step = CreationStepName::Repository;
        let target = PathBuf::from(&self.record.plan.target.display);
        if !self.record.steps.done("init") {
            self.enter("init", step)?;
            fault::point("init_entered");
            if !self.write_done(PlanWriteKind::GitInit) {
                // A `.git` the plan recognised as this creation's own and found broken.
                let dot_git = target.join(".git");
                if self.record.plan.found == PlanFound::OwnLeftover
                    && fs::symlink_metadata(&dot_git).is_ok()
                {
                    fs::remove_dir_all(&dot_git)
                        .map_err(|cause| Self::failed(step, os_error(&cause)))?;
                }
                let args = ["init", "--template=", "--initial-branch=main"]
                    .map(OsString::from)
                    .to_vec();
                self.git(step, "init", &target, args)?;
            }
            fault::point("after_init");
            self.done("init", step)?;
        }
        if !self.record.steps.done("commit") {
            self.enter("commit", step)?;
            let id = if self.write_done(PlanWriteKind::Commit) {
                self.head(&target)?
            } else {
                let identity = self.record.plan.identity.clone();
                let (name, email) = identity.map_or_else(
                    || (FALLBACK_NAME.to_owned(), FALLBACK_EMAIL.to_owned()),
                    |identity| (identity.name, identity.email),
                );
                let args: Vec<OsString> = [
                    "-c".to_owned(),
                    "commit.gpgsign=false".to_owned(),
                    "-c".to_owned(),
                    format!("user.name={name}"),
                    "-c".to_owned(),
                    format!("user.email={email}"),
                    "commit".to_owned(),
                    "--allow-empty".to_owned(),
                    "-m".to_owned(),
                    INITIAL_COMMIT.to_owned(),
                    "-m".to_owned(),
                    format!("{TRAILER}: {}", self.record.id),
                ]
                .into_iter()
                .map(OsString::from)
                .collect();
                let common = self
                    .service
                    .platform
                    .paths
                    .canonicalize(&target.join(".git"))
                    .map_err(|_| broken(internal("The new repository is not readable")))?;
                let _turn = self
                    .context
                    .queue
                    .enter(&common)
                    .map_err(|failure| Self::failed(step, failure))?;
                self.git(step, "commit", &target, args)?;
                // Git has committed and the journal has not heard of it.
                fault::point("after_commit");
                self.head(&target)?
            };
            self.record.steps.commit = Some(id);
            self.done("commit", step)?;
        }
        Ok(())
    }

    fn clone_repository(&mut self) -> Outcome<()> {
        let step = CreationStepName::Repository;
        if self.record.steps.done("clone") {
            return Ok(());
        }
        let remote = self
            .record
            .plan
            .clone_url
            .clone()
            .ok_or_else(|| broken(internal("The approved clone URL is missing")))?;
        let target = PathBuf::from(&self.record.plan.target.display);
        let entered = self.record.steps.entered("clone");
        let expected = self.record.plan.target.canonical.as_str();
        let matches_target = fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_dir())
            && self
                .service
                .platform
                .paths
                .canonicalize(&target)
                .is_ok_and(|path| path.as_str() == expected);
        let evidence = if !matches_target {
            None
        } else if entered {
            clone::inspect(self.context.runner, &target, &remote, false)
        } else {
            fs::read_dir(&target)
                .is_ok_and(|mut entries| entries.next().is_none())
                .then_some(Evidence::Empty)
        };
        match evidence {
            Some(Evidence::Complete) if self.write_done(PlanWriteKind::Clone) => {
                return self.done("clone", step);
            }
            Some(Evidence::Empty | Evidence::Partial) if !self.write_done(PlanWriteKind::Clone) => {
            }
            _ => {
                return Err(Self::failed(
                    step,
                    error(
                        "folder_not_empty",
                        "The clone target changed",
                        json!({"path": target}),
                    ),
                ));
            }
        }
        self.enter("clone", step)?;
        if evidence == Some(Evidence::Partial) {
            fs::remove_dir_all(target.join(".git"))
                .map_err(|cause| Self::failed(step, os_error(&cause)))?;
        }
        let args = [
            "clone",
            "--template=",
            "--origin",
            "origin",
            "--",
            &remote,
            ".",
        ]
        .map(OsString::from)
        .to_vec();
        self.git(step, "clone", &target, args)?;
        fault::point("after_clone");
        self.done("clone", step)
    }

    fn head(&self, target: &Path) -> Outcome<String> {
        let step = CreationStepName::Repository;
        let output = read_isolated(
            self.context.runner,
            target,
            &["rev-parse", "--verify", "HEAD"],
        )
        .map_err(|failure| Self::failed(step, failure))?;
        let text = String::from_utf8(
            output
                .checked()
                .map_err(|failure| Self::failed(step, failure))?,
        )
        .map_err(|_| broken(internal("Git named an unreadable commit")))?;
        Ok(text.trim().to_owned())
    }

    /// One Git command of the creation: its tag, unit kind and tree record go into the operation
    /// row the way a worktree step's do, so a restart can find a survivor (core IPC 4.4.3, 4.4.8).
    fn git(
        &mut self,
        step: CreationStepName,
        phase: &str,
        cwd: &Path,
        args: Vec<OsString>,
    ) -> Outcome<GitOutput> {
        let runner = self.context.runner;
        self.sequence += 1;
        let tag = format!("git:{}:{}", self.request.op_id, self.sequence);
        let kind = runner
            .unit_kind()
            .map_err(|failure| Self::failed(step, failure))?;
        let boot = self.service.platform.processes.boot_id();
        self.progress.plan = Some(crate::ipc::object(json!({
            "kind": "project_create",
            "sequence": self.sequence,
            "launch": {"tag": tag, "cwd": cwd, "boot": boot.as_str()},
        })));
        self.progress.trees.clear();
        self.progress.unit_kind = Some(kind);
        self.progress.survivors = crate::wire::terminals::Survivors::None;
        self.progress.phase = Some(phase.to_owned());
        self.write_progress()?;
        // Test build only: the launch intent is durable and no process exists yet.
        fault::point("git_intent");

        let store = self.store;
        let op_id = self.request.op_id;
        let mut progress = self.progress.clone();
        let record = |tree: &dyn ade_platform::ProcessTree| {
            progress.trees.push(
                tree.record()
                    .map_err(|_| internal("A Git process is not recorded"))?,
            );
            lock(store)?
                .update_operation(op_id, &progress, None, now(), &[])
                .map_err(store_error)
        };
        let CommandResult { result, possible } = if phase == "clone" {
            runner.mutate_clone(cwd, &args, tag, record)
        } else {
            runner.mutate_isolated(cwd, &args, tag, record)
        };
        self.progress = progress;
        self.progress.survivors = if possible {
            crate::wire::terminals::Survivors::Possible
        } else {
            crate::wire::terminals::Survivors::None
        };
        if !possible {
            self.progress.plan = None;
            self.progress.trees.clear();
            self.progress.unit_kind = None::<UnitKind>;
        }
        self.write_progress()?;
        let annotate = |mut failure: Error| {
            if phase == "clone" && failure.code == "timeout" {
                failure.message = CLONE_IN_TERMINAL.into();
                failure.details.insert("phase".into(), json!("clone"));
            }
            if possible {
                failure
                    .details
                    .insert("survivors".into(), json!("possible"));
            }
            Self::failed(step, failure)
        };
        let output = result.map_err(annotate)?;
        if output.exit_code() == Some(0) {
            return Ok(output);
        }
        let terminal_reason = (phase == "clone")
            .then(|| clone_terminal_reason(&output.stderr_tail))
            .flatten();
        let mut failure = output
            .checked()
            .err()
            .unwrap_or_else(|| internal("A failing Git command returned a successful status"));
        if let Some(reason) = terminal_reason {
            failure.message = CLONE_IN_TERMINAL.into();
            failure.details.insert("reason".into(), json!(reason));
        }
        Err(annotate(failure))
    }

    fn write_progress(&self) -> Outcome<()> {
        lock(self.store)
            .map_err(broken)?
            .update_operation(self.request.op_id, &self.progress, None, now(), &[])
            .map_err(store_error)
            .map_err(broken)
    }

    /// The child operation id of a substep: the one the journal holds, or a new one recorded
    /// before the call. A stored receipt that succeeded is returned with it (projects.md 7.2).
    fn child(
        &mut self,
        substep: &str,
        step: CreationStepName,
    ) -> Outcome<(Uuid, Option<JsonObject>)> {
        if let Some(existing) = self.record.steps.children.get(substep).cloned()
            && let Ok(id) = Uuid::parse_str(&existing)
        {
            let found = lock(self.store)
                .map_err(broken)?
                .operation(id, now())
                .map_err(store_error)
                .map_err(broken)?;
            match found {
                OperationLookup::Found(row) => match row.finished {
                    Some((_, Completion::Succeeded(result))) => return Ok((id, Some(result))),
                    // A refusal applied nothing: the next attempt is a new child.
                    Some((_, Completion::Failed(_))) => {}
                    None => return Ok((id, None)),
                },
                OperationLookup::Missing => return Ok((id, None)),
                OperationLookup::Expired | OperationLookup::Future => {}
            }
        }
        let id = Uuid::now_v7();
        self.record
            .steps
            .children
            .insert(substep.to_owned(), id.to_string());
        self.record
            .steps
            .substeps
            .insert(substep.to_owned(), Substep::Entered);
        self.persist(step, &[])?;
        Ok((id, None))
    }

    fn register(&mut self) -> Outcome<()> {
        let step = CreationStepName::Register;
        if self.record.steps.done("register") && self.record.project_id.is_some() {
            return Ok(());
        }
        let (child, stored) = self.child("register", step)?;
        if let Some(result) = stored {
            // The registration committed and the journal did not hear of it.
            let id = result
                .get("project")
                .and_then(|project| project.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| broken(internal("The registration receipt names no project")))?
                .to_owned();
            self.record.project_id = Some(id);
            self.done("register", step)?;
            return Ok(());
        }
        if self.record.kind == CreationKind::Folder {
            fault::point("register_check");
            self.check_folder_evidence()?;
        }
        let args = RegisterArgs {
            path: self.record.plan.target.display.clone(),
            key: Some(self.record.key.clone()),
            name: Some(self.record.name.clone()),
        };
        let request =
            child_request(&self.request, "project.register", child, &args).map_err(broken)?;
        // A repository ADE made is read the way ADE made it; an owner's own folder is not.
        let _isolated =
            (self.record.kind != CreationKind::Folder).then(crate::git::IsolatedReads::enter);
        let binding = CreationBinding {
            creation_id: self.record.id.clone(),
            mode: self.record.agent_mode,
            approved: (self.record.kind == CreationKind::Folder)
                .then(|| {
                    self.record
                        .plan
                        .repository
                        .clone()
                        .zip(Some(self.record.plan.branch.clone()))
                })
                .flatten(),
        };
        let result = register_for_creation(
            self.context,
            self.service.platform.paths.as_ref(),
            &request,
            args,
            &binding,
        );
        match result {
            Ok(result) if result.outcome == RegisterOutcome::Registered => {}
            Ok(_) => {
                return Err(Self::failed(
                    step,
                    error(
                        "registered_before",
                        "This repository was registered before",
                        json!({"project_id": result_project(&self.record)}),
                    ),
                ));
            }
            Err(failure) if failure.code == "creation_cancelled" => {
                return Err(Stop::Cancelled { step });
            }
            Err(failure) if failure.code == "plan_changed" => {
                // The repository moved inside the turn: the answer carries the plan as it is now.
                drop(_isolated);
                self.check_folder_evidence()?;
                return Err(Self::failed(step, failure));
            }
            Err(failure) => return Err(Self::failed(step, failure)),
        }
        self.reload()?;
        fault::point("after_register");
        Ok(())
    }

    /// For `folder`: the repository is still the one the plan showed (projects.md 7.1).
    fn check_folder_evidence(&mut self) -> Outcome<()> {
        let step = CreationStepName::Register;
        let args = self
            .record
            .args
            .clone()
            .ok_or_else(|| broken(internal("The creation has no arguments")))?;
        let input = Input {
            args,
            record: Some(self.record.clone()),
            admitted: BTreeSet::new(),
        };
        let fresh = plan::build(self.service, self.context, &input)
            .map_err(|failure| Self::failed(step, failure))?;
        if let Some(problem) = fresh.problems.first() {
            let hash = plan::plan_hash(&fresh).map_err(broken)?;
            return Err(Self::failed(step, refusal(problem, &fresh, &hash)));
        }
        if fresh.repository != self.record.plan.repository
            || fresh.branch != self.record.plan.branch
        {
            let hash = plan::plan_hash(&fresh).map_err(broken)?;
            return Err(Self::failed(step, plan_changed(&fresh, &hash)));
        }
        Ok(())
    }

    fn roles(&mut self) -> Outcome<()> {
        let step = CreationStepName::Roles;
        let project_id = self
            .record
            .project_id
            .clone()
            .ok_or_else(|| broken(internal("The creation has no project")))?;
        let args = self
            .record
            .args
            .clone()
            .ok_or_else(|| broken(internal("The creation has no arguments")))?;
        for wanted in &args.roles {
            let substep = format!("role:{}", wanted.key);
            if self.record.steps.done(&substep) {
                continue;
            }
            let account = self
                .record
                .plan
                .roles
                .iter()
                .find(|role| role.key == wanted.key)
                .and_then(|role| role.account_id.clone());
            let id = Uuid::now_v7().to_string();
            let at = now();
            let stamp = crate::supervisor::timestamp(at);
            let local = wanted
                .local
                .as_ref()
                .map(|choice| crate::agents::opencode::local::destination(choice, None))
                .transpose()
                .map_err(|failure| Self::failed(step, plain(failure)))?;
            let role = AdapterRole {
                refused_starts: Vec::new(),
                local,
                sandbox: None,
                sandbox_by: None,
                profile: self.service.new_role_profile(wanted.client, None),
                id: id.clone(),
                project_id: project_id.clone(),
                key: wanted.key.clone(),
                title: wanted.title.clone(),
                legacy_title: None,
                client: wanted.client,
                model: wanted.model.clone(),
                effort: wanted.effort.clone(),
                worktree_id: None,
                terminal_id: None,
                session: None,
                history: Vec::new(),
                state: AdapterRoleState::NeverStarted,
                usage: None,
                created_at: stamp.clone(),
                updated_at: stamp,
                removed_at: None,
                standing: wanted.standing,
                first_prompt_set: Some(wanted.prompt.is_some()),
                handover: None,
                control: None,
                recovery: None,
                unread_mail: false,
                unread_mail_count: None,
            };
            let binding = account.map(|account_id| AccountBinding {
                client: wanted.client,
                account_id,
                resolved_by: ResolvedBy::Explicit,
            });
            self.record
                .steps
                .roles
                .insert(wanted.key.clone(), id.clone());
            self.record.steps.substeps.insert(substep, Substep::Done);
            let mut changes = vec![Change::PutWaitingRole {
                role: &role,
                standing: wanted.standing.as_ref(),
                first_prompt: wanted.prompt.as_deref(),
                at,
            }];
            if let Some(text) = wanted.introduction.as_deref() {
                changes.push(Change::PutRoleIntroduction { role: &id, text });
            }
            if let Some(binding) = &binding {
                changes.push(if wanted.account_id.is_some() {
                    Change::ChooseRoleAccount { role: &id, binding }
                } else {
                    Change::PutRoleAccount { role: &id, binding }
                });
            }
            self.persist(step, &changes)?;
            let written = lock(self.store)
                .map_err(broken)?
                .role(&id)
                .map_err(store_error)
                .map_err(broken)?;
            if let Some(role) = written {
                self.service.hub.publish(
                    SubscriptionData::RoleAdded { role },
                    Some(project_id.clone()),
                );
            }
        }
        Ok(())
    }

    fn memory(&mut self) -> Outcome<()> {
        let files = self.record.plan.memory_files.clone();
        if self.record.kind != CreationKind::New
            || files.is_empty()
            || self.record.steps.done("memory:connected")
        {
            return Ok(());
        }
        let step = CreationStepName::Roles;
        let project_id = self
            .record
            .project_id
            .clone()
            .ok_or_else(|| broken(internal("The creation has no project")))?;
        let project = lock(self.store)
            .map_err(broken)?
            .project(&project_id)
            .map_err(store_error)
            .map_err(broken)?
            .filter(|project| {
                project.removed_at.is_none()
                    && project.canonical_path.as_str() == self.record.plan.target.canonical
            })
            .ok_or_else(|| Self::failed(step, memory_project_changed(&project_id)))?;
        let paths = self.service.platform.paths.as_ref();
        for file in &files {
            let key = format!("memory:{}", file.path);
            let entered = self.record.steps.entered(&key);
            let done = self.record.steps.done(&key);
            self.enter(&key, step)?;
            let result = if paths
                .file_id(project.canonical_path.as_path())
                .ok()
                .as_ref()
                == Some(&project.file_id)
            {
                super::memory::write(paths, &project.canonical_path, file, entered, done)
            } else {
                Err(std::io::ErrorKind::PermissionDenied.into())
            };
            if let Err(cause) = result {
                let mut failure = os_error(&cause);
                failure.details.insert("path".into(), json!(file.path));
                return Err(Self::failed(step, failure));
            }
            fault::point("memory_file_written");
            self.done(&key, step)?;
        }

        fault::point("before_memory_connect");
        if paths
            .file_id(project.canonical_path.as_path())
            .ok()
            .as_ref()
            != Some(&project.file_id)
        {
            return Err(Self::failed(step, memory_project_changed(&project_id)));
        }
        let mut staged = self.record.clone();
        staged
            .steps
            .substeps
            .insert("memory:connected".into(), Substep::Done);
        let roles = self.record.steps.roles.clone();
        self.persist_record(
            step,
            &[Change::PutCreatedMemory {
                project: &project,
                roles: &roles,
                files: &files,
            }],
            Some(staged),
        )?;
        let updated = {
            let store = lock(self.store).map_err(broken)?;
            store
                .roles(Some(&project_id), false)
                .map_err(store_error)
                .map_err(broken)?
        };
        for role in updated {
            if files
                .iter()
                .any(|file| file.role_key.as_deref() == Some(&role.key))
            {
                self.service.hub.publish(
                    SubscriptionData::RoleUpdated { role },
                    Some(project_id.clone()),
                );
            }
        }
        Ok(())
    }

    fn start(&mut self) -> Outcome<()> {
        let step = CreationStepName::Start;
        let project_id = self
            .record
            .project_id
            .clone()
            .ok_or_else(|| broken(internal("The creation has no project")))?;
        let args = self
            .record
            .args
            .clone()
            .ok_or_else(|| broken(internal("The creation has no arguments")))?;
        for wanted in args
            .roles
            .iter()
            .filter(|role| role.start == CreateStart::Now)
        {
            let substep = format!("start:{}", wanted.key);
            if self.record.steps.done(&substep) || self.record.steps.removed.contains(&substep) {
                continue;
            }
            // Removal comes before the child's generation: a removed role gets no Restart.
            if self.settle_unneeded(&wanted.key, step)? {
                continue;
            }
            // A start counts as made when a generation exists for its child, whatever the receipt
            // says (a core that stopped settles an admitted start as failed): it is never sent
            // again (projects.md 7.2).
            if let Some(existing) = self.record.steps.children.get(&substep).cloned()
                && self.made_start(&substep, &existing, step)?
            {
                continue;
            }
            let saved = self
                .record
                .steps
                .roles
                .get(&wanted.key)
                .cloned()
                .ok_or_else(|| broken(internal("The creation saved no role for a start")))?;
            let (child, stored) = self.child(&substep, step)?;
            if stored.is_some() {
                self.done(&substep, step)?;
                continue;
            }
            let account_id = self
                .record
                .plan
                .roles
                .iter()
                .find(|role| role.key == wanted.key)
                .and_then(|role| role.account_id.clone());
            let start = StartArgs {
                refusal_id: None,
                local: wanted.local.clone(),
                sandbox: None,
                profile: None,
                managed: None,
                project_id: project_id.clone(),
                role: RoleName {
                    key: wanted.key.clone(),
                    title: Some(wanted.title.clone()),
                },
                client: Some(wanted.client),
                client_chosen: false,
                resume_past: None,
                resume_from_session: None,
                cwd: Some(AdapterCwd::Project),
                account_id,
                by_plan: false,
                expect_account_id: None,
                confirm_full_limit: None,
                confirm_unknown_limit: None,
                model: wanted.model.clone(),
                effort: wanted.effort.clone(),
                prompt: wanted
                    .prompt
                    .as_deref()
                    .map(|text| crate::agents::introductions::team(text).into_owned()),
                size: None,
                control: None,
                task: None,
            };
            let request =
                child_request(&self.request, "agent.start", child, &start).map_err(broken)?;
            self.persist(step, &[])?;
            // The plan of the creation names an account for every start; only the wizard's own
            // field is the person's choice.
            let started = self.service.pty.start_saved_role(
                self.service,
                self.store,
                &Receipt { request },
                &start,
                wanted.account_id.is_some(),
                Some(&saved),
            );
            if let Err(failure) = started {
                // The person can have removed or started the saved role since the look.
                if self.settle_unneeded(&wanted.key, step)? {
                    continue;
                }
                return Err(Self::failed(step, plain(failure)));
            }
            self.done(&substep, step)?;
        }
        Ok(())
    }

    /// A saved role that the person removed or started gets no start from this creation.
    fn settle_unneeded(&mut self, key: &str, step: CreationStepName) -> Outcome<bool> {
        let settled = lock(self.store)
            .map_err(broken)?
            .settle_unneeded_start(&mut self.record, key)
            .map_err(store_error)
            .map_err(broken)?;
        if settled {
            self.persist(step, &[])?;
        }
        Ok(settled)
    }

    /// The evidence that a start was made (projects.md 7.2): the generation its admission recorded.
    /// A lost one is `started_lost` and a live one `started`; neither is sent again. A failed
    /// spawn keeps its error and the Restart path, and is never `started` (and never sent again)
    /// unless the owner's Restart has since given the tab a generation that did not fail.
    fn made_start(&mut self, substep: &str, child: &str, step: CreationStepName) -> Outcome<bool> {
        let (generation, later, receipt) = {
            let guard = lock(self.store).map_err(broken)?;
            let Some(generation) = guard
                .generation_for_op(child)
                .map_err(store_error)
                .map_err(broken)?
            else {
                return Ok(false);
            };
            // A later generation (the owner's Restart) is taken over only when its launch settled
            // as successful: one still pending, or one that failed, keeps the error.
            let later = guard
                .generations(Some(&generation.terminal_id))
                .map_err(store_error)
                .map_err(broken)?
                .iter()
                .any(|other| {
                    other.n > generation.n
                        && other.end_reason != Some(EndReason::SpawnFailed)
                        && other.op_id.is_some_and(|op| {
                            matches!(
                                guard
                                    .operation_row(op)
                                    .ok()
                                    .flatten()
                                    .and_then(|row| row.finished),
                                Some((_, Completion::Succeeded(_)))
                            )
                        })
                });
            let receipt = Uuid::parse_str(child)
                .ok()
                .and_then(|id| guard.operation_row(id).ok().flatten())
                .and_then(|row| row.finished)
                .and_then(|(_, completion)| match completion {
                    Completion::Failed(failure) => Some(failure),
                    Completion::Succeeded(_) => None,
                });
            (generation, later, receipt)
        };
        match generation.end_reason {
            Some(EndReason::SpawnFailed) if !later => {
                let failure = receipt.unwrap_or_else(|| {
                    error("spawn_failed", "The agent could not be started", json!({}))
                });
                Err(Stop::Failed {
                    step,
                    error: failure,
                    next: vec![CreationNext::Restart],
                })
            }
            Some(EndReason::CoreCrash | EndReason::Reboot) => {
                self.record.steps.lost.insert(substep.to_owned());
                self.done(substep, step)?;
                Ok(true)
            }
            _ => {
                self.done(substep, step)?;
                Ok(true)
            }
        }
    }

    // The end -----------------------------------------------------------------------------------

    fn finish(&mut self) -> Outcome<JsonObject> {
        fault::point("before_final");
        let project_id = self
            .record
            .project_id
            .clone()
            .ok_or_else(|| broken(internal("The creation has no project")))?;
        let mut project = crate::projects::current(self.context, &project_id).map_err(broken)?;
        self.service.mark_paused(std::slice::from_mut(&mut project));
        project.creation = None;
        let at = now();
        let mut done = self.record.clone();
        done.state = CreationState::Done;
        done.failure = None;
        done.args = None;
        done.updated_at = at;
        let announced = project.clone();
        let result = crate::ipc::object(CreationResult {
            creation: super::creation_view(&done),
            project,
        });
        {
            let mut guard = lock(self.store).map_err(broken)?;
            // The final transaction commits `done` only while the creation still runs: a cancel
            // that committed first wins (projects.md 7.4).
            let current = guard
                .creation(&self.record.id)
                .map_err(store_error)
                .map_err(broken)?;
            match current.map(|row| row.state) {
                Some(CreationState::Running) => {}
                Some(CreationState::Cancelling) => {
                    return Err(Stop::Cancelled {
                        step: CreationStepName::Start,
                    });
                }
                _ => return Err(broken(internal("The creation is no longer running"))),
            }
            // The project is read in the same transaction: a removed project is not finished.
            let live = guard
                .project(&project_id)
                .map_err(store_error)
                .map_err(broken)?
                .is_some_and(|row| row.removed_at.is_none());
            if !live {
                return Err(broken(error(
                    "conflict",
                    "The project was removed before its creation finished",
                    json!({"creation_id": self.record.id, "removed": true}),
                )));
            }
            self.progress.phase = Some("done".into());
            guard
                .update_operation(
                    self.request.op_id,
                    &self.progress,
                    Some(&Completion::Succeeded(result.clone())),
                    at,
                    &[Change::PutCreation(&done)],
                )
                .map_err(store_error)
                .map_err(broken)?;
            publish_operation(self.service, &guard, self.request.op_id);
        }
        publish_updated(self.service, &done);
        // The registration announced the project before its mode and its creation were final.
        self.service.hub.publish(
            SubscriptionData::ProjectUpdated { project: announced },
            Some(project_id),
        );
        self.record = done;
        Ok(result)
    }

    /// The end of a run: the result, or the failure recorded with the operation's receipt.
    fn settle(mut self, outcome: Outcome<()>) -> Result<JsonObject, Error> {
        match outcome.and_then(|()| self.finish()) {
            Ok(result) => Ok(result),
            Err(Stop::Cancelled { step }) => {
                let failure = cancelled(&self.record.id, step);
                self.complete_failed(&failure, None)?;
                Err(failure)
            }
            Err(Stop::Failed {
                step,
                mut error,
                next,
            }) => {
                error.admitted = true;
                error
                    .details
                    .insert("creation_id".into(), json!(self.record.id));
                error.details.insert("step".into(), json!(step_text(step)));
                let mut failed = self.record.clone();
                failed.state = CreationState::Failed;
                failed.updated_at = now();
                failed.failure = Some(CreationFailure {
                    step,
                    error: error.clone(),
                    next,
                });
                // The failure is written only while the creation still runs, in the transaction
                // that reads its state: a cancel that committed first wins (projects.md 7.4), and
                // a creation another transaction already ended is left as it is.
                let mut guard = lock(self.store)?;
                // The role can be removed or started between the refused start and this write.
                guard.offer_retry(&mut failed, None).map_err(store_error)?;
                let state = guard
                    .creation(&self.record.id)
                    .map_err(store_error)?
                    .map(|row| row.state);
                let (outcome, record) = match state {
                    Some(CreationState::Running) => (error, Some(&failed)),
                    Some(CreationState::Cancelling) => (cancelled(&self.record.id, step), None),
                    _ => (error, None),
                };
                let changes: Vec<Change<'_>> =
                    record.map(Change::PutCreation).into_iter().collect();
                guard
                    .update_operation(
                        self.request.op_id,
                        &self.progress,
                        Some(&Completion::Failed(outcome.clone())),
                        now(),
                        &changes,
                    )
                    .map_err(store_error)?;
                publish_operation(self.service, &guard, self.request.op_id);
                drop(guard);
                if record.is_some() {
                    publish_updated(self.service, &failed);
                }
                Err(outcome)
            }
            Err(Stop::Broken(failure)) => {
                let mut failure = failure;
                failure.admitted = true;
                self.complete_failed(&failure, None)?;
                Err(failure)
            }
        }
    }

    fn complete_failed(
        &mut self,
        failure: &Error,
        record: Option<&CreationRecord>,
    ) -> Result<(), Error> {
        let mut guard = lock(self.store)?;
        let changes: Vec<Change<'_>> = record.map(Change::PutCreation).into_iter().collect();
        guard
            .update_operation(
                self.request.op_id,
                &self.progress,
                Some(&Completion::Failed(failure.clone())),
                now(),
                &changes,
            )
            .map_err(store_error)?;
        publish_operation(self.service, &guard, self.request.op_id);
        Ok(())
    }
}

fn result_project(record: &CreationRecord) -> Value {
    record
        .project_id
        .as_ref()
        .map_or(Value::Null, |id| json!(id))
}

fn create_dir(path: &Path) -> Result<(), Error> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(cause) if cause.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(cause) => Err(os_error(&cause)),
    }
}

fn os_error(cause: &std::io::Error) -> Error {
    let code = match cause.kind() {
        ErrorKind::PermissionDenied => "permission_denied",
        ErrorKind::NotFound => "path_not_found",
        _ => "io",
    };
    error(
        "os_error",
        "The folder could not be written",
        json!({"op": "project.create", "platform_code": code}),
    )
}

/// The actions the owner is offered after a failure (projects.md 7.2).
fn next_for(step: CreationStepName, failure: &Error) -> Vec<CreationNext> {
    let reason = failure.details.get("reason").and_then(Value::as_str);
    let phase = failure.details.get("phase").and_then(Value::as_str);
    match (step, failure.code.as_str()) {
        (CreationStepName::Repository, "git_failed")
            if matches!(reason, Some("clone_auth_required" | "clone_timeout")) =>
        {
            vec![CreationNext::Retry, CreationNext::OpenAsFolder]
        }
        (CreationStepName::Repository, "timeout") if phase == Some("clone") => {
            vec![CreationNext::Retry, CreationNext::OpenAsFolder]
        }
        (_, "folder_not_empty" | "folder_taken") => {
            vec![CreationNext::ChooseAnotherName, CreationNext::OpenAsFolder]
        }
        (_, "already_exists" | "registered_before") => vec![CreationNext::OpenProject],
        (CreationStepName::Start, "no_account") => vec![CreationNext::ChooseAccount],
        (CreationStepName::Start, "account_unusable") => {
            if matches!(reason, Some("signed_out" | "expired")) {
                vec![CreationNext::ChooseAccount, CreationNext::SignIn]
            } else {
                vec![CreationNext::ChooseAccount]
            }
        }
        (CreationStepName::Start, "client_not_installed") => vec![CreationNext::InstallClient],
        (CreationStepName::Start, _) if failure.admitted => vec![CreationNext::Restart],
        _ => vec![CreationNext::Retry],
    }
}

const CLONE_IN_TERMINAL: &str = "Clone in a terminal tab, then choose that folder";

fn clone_terminal_reason(stderr: &str) -> Option<&'static str> {
    let stderr = stderr.to_ascii_lowercase();
    if [
        "operation too slow",
        "connection timed out",
        "operation timed out",
        "timeout was reached",
    ]
    .iter()
    .any(|phrase| stderr.contains(phrase))
        || (stderr.contains("timeout, server ") && stderr.contains(" not responding"))
    {
        return Some("clone_timeout");
    }
    [
        "terminal prompts disabled",
        "could not read username",
        "could not read password",
        "unable to get password from user",
        "told us to quit",
        "authentication failed",
        "permission denied (",
        "host key verification failed",
    ]
    .iter()
    .any(|phrase| stderr.contains(phrase))
    .then_some("clone_auth_required")
}
