//! `project.plan` (projects.md 2.1, 4 and 7.2): the plan of a new local project and its hash.
//!
//! The planner reads the disk, Git, the store and the account registry and changes none of them.
//! Every check that `project.create` runs before admission is made here and a failed one becomes
//! an entry of `plan.problems`; only a request that cannot be planned at all is an error.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use ade_platform::{CanonicalPath, NameProblem, Paths};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::agents::introduction::MAX_CHARS;
use crate::git::{GitContext, read_isolated, run_git_read};
use crate::store::{CreationRecord, Store, hash_arguments};
use crate::supervisor::{Service, now};
use crate::wire::JsonObject;
use crate::wire::accounts::ResolveArgs;
use crate::wire::agents::{AccountClient, AdapterAgentMode};
use crate::wire::common::{Error, ErrorCode};
use crate::wire::projects::{
    CreateArgs, CreateCode, CreatePlan, CreateRole, CreateStart, CreationKind, CreationState,
    CreationStepName, PlanArgs, PlanFound, PlanIdentity, PlanPath, PlanProblem, PlanRepository,
    PlanResult, PlanRole, PlanWrite, PlanWriteKind, PlanWriteState, RegisterArgs, RegisterOutcome,
};

use super::super::repository::{
    Repository, checked_stdout, exit_code, path_error, read, stdout, symbolic_ref,
};
use super::super::{error, lock, registration, store_error};
use super::clone::{self, Evidence};
use super::{FALLBACK_EMAIL, FALLBACK_NAME, INITIAL_COMMIT, TRAILER};

/// The commit message of a plan that has no creation id yet (projects.md 3).
const PLACEHOLDER: &str = "<creation id>";

/// The plan and its hash for a `project.plan` request.
pub(crate) fn plan(
    service: &Service,
    context: &GitContext<'_>,
    args: &PlanArgs,
) -> Result<PlanResult, Error> {
    let input = Input::from_request(context, args)?;
    let plan = build(service, context, &input)?;
    let plan_hash = plan_hash(&plan)?;
    Ok(PlanResult { plan, plan_hash })
}

/// What the plan is made of: the answers, and the creation when the request continues one.
pub(crate) struct Input {
    pub args: CreateArgs,
    pub record: Option<CreationRecord>,
    /// The keys of the roles whose start was admitted: a generation exists for the start's child
    /// operation (projects.md 7.2). A start that was only entered or refused is not among them.
    pub admitted: BTreeSet<String>,
}

impl Input {
    pub(crate) fn from_request(context: &GitContext<'_>, args: &PlanArgs) -> Result<Self, Error> {
        match args {
            PlanArgs::New { args } => Ok(Self {
                args: args.clone(),
                record: None,
                admitted: BTreeSet::new(),
            }),
            PlanArgs::Continue {
                creation_id,
                choose,
            } => {
                let (record, admitted) = {
                    let store = lock(context.store)?;
                    let mut record = store
                        .creation(creation_id)
                        .map_err(store_error)?
                        .filter(|record| record.dismissed_at.is_none())
                        .ok_or_else(|| {
                            error(
                                "not_found",
                                "Creation not found",
                                json!({"kind": "creation", "id": creation_id}),
                            )
                        })?;
                    let admitted = admitted_starts(&store, &record)?;
                    // A saved role that the person removed or started is asked nothing.
                    let now: Vec<String> = (record.plan.roles.iter())
                        .filter(|role| role.start == CreateStart::Now)
                        .map(|role| role.key.clone())
                        .collect();
                    for key in &now {
                        store
                            .settle_unneeded_start(&mut record, key)
                            .map_err(store_error)?;
                    }
                    (record, admitted)
                };
                Self::continuing(
                    record,
                    choose
                        .as_ref()
                        .map(|c| (c.key.as_str(), c.account_id.as_str())),
                    admitted,
                )
            }
        }
    }

    /// The arguments of a failed creation with the approved accounts of its stored plan, and the
    /// account the owner chose for one role when `choose` is given (projects.md 5, 7.3).
    pub(crate) fn continuing(
        record: CreationRecord,
        choose: Option<(&str, &str)>,
        admitted: BTreeSet<String>,
    ) -> Result<Self, Error> {
        let id = &record.id;
        match record.state {
            CreationState::Done => {
                return Err(error(
                    "creation_finished",
                    "The creation is finished",
                    json!({"creation_id": id}),
                ));
            }
            CreationState::Running | CreationState::Cancelling => {
                // A running creation is retryable once it stops (core-ipc 15.3).
                let mut refusal = error(
                    "creation_running",
                    "The creation is still running",
                    json!({"creation_id": id}),
                );
                refusal.retryable = true;
                return Err(refusal);
            }
            // `creation_cancelled` is the answer of a mutation that stopped at a cancel (admitted);
            // a read that asks to continue a cancelled creation gets an argument error.
            CreationState::Cancelled => return Err(invalid("/continue", "creation_cancelled")),
            CreationState::Failed => {}
        }
        let mut args = record.args.clone().ok_or_else(|| {
            error(
                "internal",
                "The creation has no stored arguments",
                json!({"incident": id}),
            )
        })?;
        for role in &mut args.roles {
            if role.start == CreateStart::Now
                && let Some(planned) = record.plan.roles.iter().find(|p| p.key == role.key)
            {
                role.account_id = planned.account_id.clone();
            }
        }
        if let Some((key, account_id)) = choose {
            let at_start = record
                .failure
                .as_ref()
                .is_some_and(|failure| failure.step == CreationStepName::Start);
            if !at_start {
                return Err(invalid("/choose", "not_at_start"));
            }
            let role = args
                .roles
                .iter_mut()
                .find(|role| {
                    role.key == key
                        && role.start == CreateStart::Now
                        && !started(&record, &admitted, key)
                })
                .ok_or_else(|| invalid("/choose/key", "no_such_start"))?;
            role.account_id = Some(account_id.to_owned());
        }
        Ok(Self {
            args,
            record: Some(record),
            admitted,
        })
    }
}

/// Whether no start of role `key` is to be made: the journal says it is done or its role removed,
/// or a generation exists for its child operation. `entered` alone is not enough, and a refusal
/// before admission leaves no generation, so such a start is made again on the approved account
/// (projects.md 7.2).
fn started(record: &CreationRecord, admitted: &BTreeSet<String>, key: &str) -> bool {
    let substep = format!("start:{key}");
    record.steps.done(&substep) || record.steps.removed.contains(&substep) || admitted.contains(key)
}

fn admitted_starts(store: &Store, record: &CreationRecord) -> Result<BTreeSet<String>, Error> {
    let mut keys = BTreeSet::new();
    for (substep, child) in &record.steps.children {
        if let Some(key) = substep.strip_prefix("start:")
            && store.has_generation_for_op(child).map_err(store_error)?
        {
            keys.insert(key.to_owned());
        }
    }
    Ok(keys)
}

pub(super) fn invalid(pointer: &str, reason: &str) -> Error {
    error(
        "invalid_argument",
        "Invalid project argument",
        json!({"pointer": pointer, "reason": reason}),
    )
}

/// The hash of projects.md 2.1: SHA-256 in hex of the RFC 8785 form of the plan without `problems`.
pub(crate) fn plan_hash(plan: &CreatePlan) -> Result<String, Error> {
    let Value::Object(mut value) = serde_json::to_value(plan).map_err(|_| internal())? else {
        return Err(internal());
    };
    value.remove("problems");
    let digest = hash_arguments(&value).map_err(|_| internal())?;
    Ok(hex(&digest))
}

fn internal() -> Error {
    error(
        "internal",
        "The project plan could not be built",
        json!({"incident": uuid::Uuid::now_v7().to_string()}),
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A problem from an error that a check returned. A request the core cannot plan at all stays an
/// error (projects.md 2.1).
fn push(
    problems: &mut Vec<PlanProblem>,
    failure: Error,
    pointer: Option<&str>,
) -> Result<(), Error> {
    if matches!(
        failure.code.as_str(),
        "path_unsupported" | "path_too_long" | "internal"
    ) {
        return Err(failure);
    }
    let pointer = pointer.map(str::to_owned).or_else(|| {
        failure
            .details
            .get("pointer")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    problems.push(PlanProblem {
        code: failure.code,
        pointer,
        details: failure.details,
    });
    Ok(())
}

fn problem(code: &str, pointer: Option<&str>, details: Value) -> PlanProblem {
    PlanProblem {
        code: code.to_owned(),
        pointer: pointer.map(str::to_owned),
        details: match details {
            Value::Object(details) => details,
            _ => JsonObject::new(),
        },
    }
}

fn name_reason(problem: NameProblem) -> &'static str {
    match problem {
        NameProblem::Empty => "empty",
        NameProblem::TooLong { .. } => "too_long",
        NameProblem::BadChar(_) => "bad_char",
        NameProblem::EdgeHyphen => "edge_hyphen",
        NameProblem::ReservedName => "reserved_name",
    }
}

pub(crate) fn build(
    service: &Service,
    context: &GitContext<'_>,
    input: &Input,
) -> Result<CreatePlan, Error> {
    let paths = service.platform.paths.as_ref();
    let args = &input.args;
    let record = input.record.as_ref();
    let journal = record.map(|record| &record.steps);
    let mut problems = Vec::new();

    // Check 1: the arguments.
    let name = args.name.trim().to_owned();
    let key_ok = match paths.check_slug(&args.key) {
        Ok(()) => true,
        Err(reason) => {
            problems.push(problem(
                "invalid_argument",
                Some("/key"),
                json!({"pointer": "/key", "reason": name_reason(reason)}),
            ));
            false
        }
    };
    if name.is_empty() || name.chars().count() > 255 {
        problems.push(problem(
            "invalid_argument",
            Some("/name"),
            json!({"pointer": "/name", "reason": "length"}),
        ));
    }
    check_roles(paths, args, &mut problems);
    let clone_url = match &args.code {
        CreateCode::Clone { url } if clone::valid(url) => Some(url.clone()),
        CreateCode::Clone { .. } => {
            problems.push(problem(
                "invalid_argument",
                Some("/code/url"),
                json!({"pointer": "/code/url", "reason": "clone_url"}),
            ));
            None
        }
        _ => None,
    };

    // Check 3: the registry and the other creations.
    // This creation's own registration is not a collision: it is found by the project id the journal
    // names, and it counts as done only while that project is live (projects.md 7.2).
    let own_project = record.and_then(|record| record.project_id.clone());
    let (taken, rivals, own_live) = {
        let store = lock(context.store)?;
        let taken = store
            .projects(false)
            .map_err(store_error)?
            .into_iter()
            .find(|project| {
                project.key == args.key && Some(project.id.as_str()) != own_project.as_deref()
            })
            .map(|project| project.id);
        let rivals = store.creations_holding_target().map_err(store_error)?;
        let own_live = match &own_project {
            Some(id) => store
                .project(id)
                .map_err(store_error)?
                .is_some_and(|project| project.removed_at.is_none()),
            None => false,
        };
        (taken, rivals, own_live)
    };
    let register_live = journal.is_some_and(|journal| journal.done("register")) && own_live;
    // A Git process of this creation may still write: the fence comes first, and nothing at the
    // target is looked at, so no recovery is shown from a repository that is changing (7.2).
    let survivors =
        record.is_some_and(|record| super::settle::fence_holds(service, context.store, record));
    let look = Look {
        inspect: !survivors,
        register_live,
    };
    if let Some(id) = &taken {
        problems.push(problem(
            "project_key_taken",
            Some("/key"),
            json!({"project_id": id}),
        ));
    }
    let own_id = record.map(|record| record.id.as_str());

    // The root and the target.
    let root = context.projects_root;
    let root_missing = !root.as_path().try_exists().unwrap_or(true);
    if root_missing {
        let parent = root.as_path().parent();
        if parent.is_none_or(|parent| !parent.is_dir()) {
            problems.push(problem(
                "path_not_found",
                None,
                json!({"path": parent.unwrap_or(root.as_path())}),
            ));
        }
    } else if !root.as_path().is_dir() {
        problems.push(problem(
            "path_not_found",
            None,
            json!({"path": root.as_str()}),
        ));
    }
    let root_path = PlanPath {
        display: root.as_str().to_owned(),
        canonical: root.as_str().to_owned(),
    };

    let mut evidence = Target {
        path: root_path.clone(),
        found: PlanFound::None,
        repository: None,
        leftover: None,
    };
    let kind = match &args.code {
        CreateCode::New => CreationKind::New,
        CreateCode::Folder { .. } => CreationKind::Folder,
        CreateCode::Clone { .. } => CreationKind::Clone,
    };
    match &args.code {
        CreateCode::New | CreateCode::Clone { .. } if key_ok => {
            evidence = plan_new_target(service, context, paths, input, root, look, &mut problems)?;
            // A registration the journal calls done whose project is gone is a registration to
            // restore, not a done step.
            if let Some(id) = &own_project
                && journal.is_some_and(|journal| journal.done("register"))
                && !own_live
            {
                problems.push(registered_before(id, "restore"));
            }
        }
        CreateCode::New | CreateCode::Clone { .. } => {}
        CreateCode::Folder { path } => {
            evidence =
                plan_folder_target(service, context, paths, input, path, look, &mut problems)?;
        }
    }
    if let Some(rival) = rivals.iter().find(|rival| {
        Some(rival.id.as_str()) != own_id
            && (rival.key == args.key || rival.canonical_path == evidence.path.canonical)
    }) {
        problems.push(problem(
            "creation_in_progress",
            None,
            json!({"creation_id": rival.id}),
        ));
    }

    if survivors && let Some(record) = record {
        problems.push(problem(
            "creation_in_progress",
            None,
            json!({"creation_id": record.id, "survivors": "possible"}),
        ));
    }

    // Identity of the first commit.
    let identity = if kind == CreationKind::New {
        match record.and_then(|record| record.plan.identity.clone()) {
            Some(identity) => Some(identity),
            None => identity_of(context, paths, &mut problems),
        }
    } else {
        if clone_url.is_some()
            && let Err(failure) = read_isolated(context.runner, paths.home(), &["--version"])
            && failure.code == "unavailable"
        {
            problems.push(problem("unavailable", None, json!({"dependency": "git"})));
        }
        None
    };

    // Roles with their accounts.
    let roles = plan_roles(service, input, own_project.as_deref(), &mut problems)?;

    // A role whose key is no slug stays in the draft and its problem; no write names it.
    let valid_roles: Vec<&CreateRole> = args
        .roles
        .iter()
        .filter(|role| paths.check_slug(&role.key).is_ok())
        .collect();
    let started = record.map_or_else(BTreeSet::new, |record| {
        valid_roles
            .iter()
            .filter(|role| started(record, &input.admitted, &role.key))
            .map(|role| role.key.clone())
            .collect()
    });
    let writes = writes(
        &valid_roles,
        &Facts {
            register_live,
            started,
        },
        kind,
        root_missing,
        &root_path,
        &evidence,
        record,
    );
    let message = commit_message(record);
    let writes = writes
        .into_iter()
        .map(|mut write| {
            if write.what == PlanWriteKind::Commit {
                write.message = Some(message.clone());
            }
            write
        })
        .collect();
    let branch = (kind == CreationKind::New).then(|| "main".to_owned());
    let branch = match (&evidence.repository, kind) {
        (Some(_), CreationKind::Folder) => evidence_branch(&evidence),
        _ => branch,
    };
    // A pre-existing target (including an empty folder) gets the same
    // read-only discovery as an added checkout.
    let memory_files = if let Some(record) = record {
        record.plan.memory_files.clone()
    } else if kind == CreationKind::New
        && key_ok
        && args.set_up_memory
        && evidence.found == PlanFound::None
    {
        super::memory::plan(&valid_roles)
    } else {
        Vec::new()
    };
    Ok(CreatePlan {
        creation_id: record.map(|record| record.id.clone()),
        root: root_path,
        target: evidence.path,
        root_missing,
        kind,
        found: evidence.found,
        branch,
        identity,
        repository: evidence.repository.map(|(repository, _)| repository),
        clone_url,
        key: args.key.clone(),
        name,
        agent_mode: args.agent_mode,
        roles,
        writes,
        memory_files,
        problems,
    })
}

fn commit_message(record: Option<&CreationRecord>) -> String {
    format!(
        "{INITIAL_COMMIT}\n\n{TRAILER}: {}",
        record.map_or(PLACEHOLDER, |record| record.id.as_str())
    )
}

/// The checked-out branch recorded with a folder's repository evidence.
fn evidence_branch(target: &Target) -> Option<String> {
    target
        .repository
        .as_ref()
        .and_then(|(_, branch)| branch.clone())
}

struct Target {
    path: PlanPath,
    found: PlanFound,
    /// The evidence of a `folder`, and its checked-out branch.
    repository: Option<(PlanRepository, Option<String>)>,
    /// What a continue found of its own earlier steps at a target it prepared.
    leftover: Option<Leftover>,
}

/// How a target is looked at: not at all while a Git process of the creation may still write, and
/// with the registration of an earlier step credited only while its project is live.
#[derive(Clone, Copy)]
struct Look {
    inspect: bool,
    register_live: bool,
}

/// What the journal and the child evidence say has happened, for the plan's writes.
struct Facts {
    register_live: bool,
    started: BTreeSet<String>,
}

/// The steps of the repository step that the target already shows (projects.md 7.2).
#[derive(Clone, Copy)]
enum Leftover {
    New { init: bool, commit: bool },
    Clone(Evidence),
}

fn check_roles(paths: &dyn Paths, args: &CreateArgs, problems: &mut Vec<PlanProblem>) {
    let roles = &args.roles;
    if roles.is_empty() || roles.len() > 16 {
        problems.push(problem(
            "invalid_argument",
            Some("/roles"),
            json!({"pointer": "/roles", "reason": "count"}),
        ));
    }
    for (index, role) in roles.iter().enumerate() {
        let at = |field: &str| format!("/roles/{index}/{field}");
        if let Err(reason) = paths.check_slug(&role.key) {
            let pointer = at("key");
            problems.push(problem(
                "invalid_argument",
                Some(&pointer),
                json!({"pointer": pointer, "reason": name_reason(reason)}),
            ));
        } else if roles[..index].iter().any(|other| other.key == role.key) {
            let pointer = at("key");
            problems.push(problem(
                "invalid_argument",
                Some(&pointer),
                json!({"pointer": pointer, "reason": "duplicate"}),
            ));
        }
        let title = role.title.trim().chars().count();
        if title == 0 || title > 80 {
            let pointer = at("title");
            problems.push(problem(
                "invalid_argument",
                Some(&pointer),
                json!({"pointer": pointer, "reason": "length"}),
            ));
        }
        if let Some(reason) = introduction_problem(args.agent_mode, role) {
            let pointer = at("introduction");
            problems.push(problem(
                "invalid_argument",
                Some(&pointer),
                json!({"pointer": pointer, "reason": reason}),
            ));
        }
    }
    match args.agent_mode {
        AdapterAgentMode::Single => {
            if roles.len() != 1 || roles[0].key != "agent" {
                problems.push(problem(
                    "invalid_argument",
                    Some("/roles"),
                    json!({"pointer": "/roles", "reason": "single_needs_agent"}),
                ));
            }
        }
        AdapterAgentMode::Team => {
            if !roles.iter().any(|role| role.key == "pm") {
                problems.push(problem(
                    "invalid_argument",
                    Some("/roles"),
                    json!({"pointer": "/roles", "reason": "team_needs_pm"}),
                ));
            }
        }
    }
}

/// Why the core does not take a role's introduction: only a project's one agent has one, and a
/// role of a team is introduced by its first message (projects.md 1.1).
fn introduction_problem(mode: AdapterAgentMode, role: &CreateRole) -> Option<&'static str> {
    let text = role.introduction.as_ref()?;
    if mode != AdapterAgentMode::Single {
        return Some("single_only");
    }
    if text.trim().is_empty() || text.chars().count() > MAX_CHARS {
        return Some("length");
    }
    text.contains('\0').then_some("characters")
}

fn entries(path: &Path) -> std::io::Result<Vec<std::ffi::OsString>> {
    fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect()
}

fn display_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn plan_new_target(
    service: &Service,
    context: &GitContext<'_>,
    paths: &dyn Paths,
    input: &Input,
    root: &CanonicalPath,
    look: Look,
    problems: &mut Vec<PlanProblem>,
) -> Result<Target, Error> {
    let args = &input.args;
    let record = input.record.as_ref();
    let display = root.as_path().join(&args.key);
    let canonical = paths
        .canonicalize(&display)
        .map_err(|cause| path_error(cause, &display))?;
    let path = PlanPath {
        display: display_of(&display),
        canonical: canonical.as_str().to_owned(),
    };
    let mut target = Target {
        path,
        found: PlanFound::None,
        repository: None,
        leftover: None,
    };
    if !paths.is_within(root, &canonical) {
        problems.push(problem(
            "path_outside_root",
            None,
            json!({"root": root.as_str()}),
        ));
        return Ok(target);
    }
    if !look.inspect {
        return Ok(target);
    }
    // The worktrees of an earlier project with the same key never mix in.
    let worktrees = root.as_path().join(".worktrees").join(&args.key);
    match fs::symlink_metadata(&worktrees) {
        Ok(meta) if !meta.is_dir() || entries(&worktrees).map_or(true, |list| !list.is_empty()) => {
            problems.push(problem(
                "folder_not_empty",
                None,
                json!({"path": display_of(&worktrees)}),
            ));
        }
        _ => {}
    }
    let meta = match fs::symlink_metadata(&display) {
        Ok(meta) => meta,
        Err(cause) if cause.kind() == ErrorKind::NotFound => return Ok(target),
        Err(_) => {
            problems.push(problem(
                "os_error",
                None,
                json!({"op": "project.plan", "platform_code": "io"}),
            ));
            return Ok(target);
        }
    };
    if !meta.is_dir() {
        let kind = if meta.is_symlink() { "link" } else { "file" };
        problems.push(problem(
            "folder_taken",
            None,
            json!({"path": display_of(&display), "kind": kind}),
        ));
        return Ok(target);
    }
    let list = entries(&display).map_err(|_| internal())?;
    if list.is_empty() {
        target.found = PlanFound::EmptyDir;
        return Ok(target);
    }
    if let Some(record) = record
        && let Some(leftover) = match &args.code {
            CreateCode::Clone { url } if record.steps.entered("clone") && clone::valid(url) => {
                clone::inspect(context.runner, &display, url, record.steps.done("clone"))
                    .map(Leftover::Clone)
            }
            CreateCode::New => own_leftover(context, record, &display, &list)?,
            _ => None,
        }
    {
        target.found = PlanFound::OwnLeftover;
        target.leftover = Some(leftover);
        return Ok(target);
    }
    // Another repository's registration decides which refusal this is.
    match Repository::discover(context, paths, &display_of(&display)) {
        Ok(repository) => {
            let outcome = registered(
                service,
                context,
                paths,
                &repository,
                &display_of(&display),
                args,
            );
            match outcome {
                Ok(Some(problem)) => problems.push(problem),
                Ok(None) => folder_not_empty(problems, &display),
                Err(failure) => push(problems, failure, None)?,
            }
        }
        Err(_) => folder_not_empty(problems, &display),
    }
    Ok(target)
}

fn folder_not_empty(problems: &mut Vec<PlanProblem>, path: &Path) {
    problems.push(problem(
        "folder_not_empty",
        None,
        json!({"path": display_of(path)}),
    ));
}

/// The registration check of `project.register` for a repository: `Some` is the refusal that the
/// plan reports (`already_exists`, `registered_before`), `None` is a repository nobody registered.
fn registered(
    _service: &Service,
    context: &GitContext<'_>,
    paths: &dyn Paths,
    repository: &Repository,
    display: &str,
    args: &CreateArgs,
) -> Result<Option<PlanProblem>, Error> {
    let store = lock(context.store)?;
    let register = RegisterArgs {
        path: display.to_owned(),
        key: Some(args.key.clone()),
        name: Some(args.name.trim().to_owned()),
    };
    match registration(&store, paths, repository, &register, now()) {
        Ok((project, RegisterOutcome::Restored)) => {
            Ok(Some(registered_before(&project.id, "restore")))
        }
        Ok((project, RegisterOutcome::Relocated)) => {
            Ok(Some(registered_before(&project.id, "relocate")))
        }
        Ok((_, RegisterOutcome::Registered)) => Ok(None),
        Err(failure) if failure.code == "already_exists" => {
            let id = failure.details.get("id").cloned().unwrap_or(Value::Null);
            Ok(Some(problem(
                "already_exists",
                None,
                json!({"kind": "project", "id": id, "project_id": id}),
            )))
        }
        // A taken key is reported once, by the key check.
        Err(failure) if failure.code == "project_key_taken" => Ok(None),
        Err(failure) => Err(failure),
    }
}

fn registered_before(project_id: &str, outcome: &str) -> PlanProblem {
    problem(
        "registered_before",
        None,
        json!({"project_id": project_id, "outcome": outcome}),
    )
}

/// The rule of projects.md 7.2: a target is this creation's own when it holds only what the
/// creation's entered steps could have produced.
fn own_leftover(
    context: &GitContext<'_>,
    record: &CreationRecord,
    target: &Path,
    list: &[OsString],
) -> Result<Option<Leftover>, Error> {
    // A repository ADE made is read the way ADE made it, whatever the owner's shell exports.
    let _isolated = crate::git::IsolatedReads::enter();
    let journal = &record.steps;
    let git_dir = target.join(".git");
    // A probe that cannot be asked is unknown, and unknown never recovers anything: the target is
    // then an occupied folder like any other.
    let probe = |arguments: &[&str]| read(context.runner, target, arguments).ok();
    // A repository the commit step recorded: its commit must still lead to `main` (the owner may
    // have committed more since, and may have moved `main` elsewhere).
    if journal.done("commit")
        && let Some(commit) = &journal.commit
    {
        let own = probe(&["merge-base", "--is-ancestor", commit, "refs/heads/main"])
            .is_some_and(|output| exit_code(&output.status) == 0);
        return Ok(own.then_some(Leftover::New {
            init: true,
            commit: true,
        }));
    }
    if !(journal.entered("init") || journal.entered("commit")) {
        return Ok(None);
    }
    if list.len() != 1 || list[0] != ".git" || !git_dir.is_dir() {
        return Ok(None);
    }
    // `init` was entered and `.git` is whole or broken. A broken one, shown by Git itself, is ADE's
    // own: nothing else could have written an otherwise empty target.
    let Some(absolute) = probe(&["rev-parse", "--absolute-git-dir"]) else {
        return Ok(None);
    };
    // Git's own answer decides: it ran and named another directory (0), or it ran and said it is
    // no repository (its fatal exit, 128). A signal, a timeout or any other code is unknown.
    let whole = match exit_code(&absolute.status) {
        0 => fs::canonicalize(stdout(&absolute)?).ok() == fs::canonicalize(&git_dir).ok(),
        128 => false,
        _ => return Ok(None),
    };
    if !whole {
        return Ok(Some(Leftover::New {
            init: false,
            commit: false,
        }));
    }
    let Some(status) = probe(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignored",
    ]) else {
        return Ok(None);
    };
    if exit_code(&status.status) != 0 || !status.stdout.is_empty() {
        return Ok(None);
    }
    // `HEAD` must name `main` and `main` must be missing: unborn is what Git says of HEAD, not a
    // missing `refs/heads/main` of a repository whose branch was renamed. Any other answer is
    // unknown.
    let Some(head) = probe(&["symbolic-ref", "--quiet", "HEAD"]) else {
        return Ok(None);
    };
    if exit_code(&head.status) != 0 || stdout(&head)? != "refs/heads/main" {
        return Ok(None);
    }
    let Some(main) = probe(&["rev-parse", "--verify", "--quiet", "refs/heads/main"]) else {
        return Ok(None);
    };
    match exit_code(&main.status) {
        1 => {
            return Ok(Some(Leftover::New {
                init: true,
                commit: false,
            }));
        }
        0 => {}
        _ => return Ok(None),
    }
    let Some(count) = probe(&["rev-list", "--count", "refs/heads/main"]) else {
        return Ok(None);
    };
    if exit_code(&count.status) != 0 || stdout(&count)? != "1" {
        return Ok(None);
    }
    let Some(message) = probe(&["log", "-1", "--format=%B", "refs/heads/main"]) else {
        return Ok(None);
    };
    let message = checked_stdout(&message)?;
    let wanted = format!("{TRAILER}: {}", record.id);
    Ok(message
        .lines()
        .any(|line| line == wanted)
        .then_some(Leftover::New {
            init: true,
            commit: true,
        }))
}

fn plan_folder_target(
    service: &Service,
    context: &GitContext<'_>,
    paths: &dyn Paths,
    input: &Input,
    path: &str,
    look: Look,
    problems: &mut Vec<PlanProblem>,
) -> Result<Target, Error> {
    let args = &input.args;
    let record = input.record.as_ref();
    let given = Path::new(path);
    // The plan shows an absolute canonical path, so a relative one is no argument to plan.
    if !given.is_absolute() {
        return Err(invalid("/code/path", "not_absolute"));
    }
    let canonical = match paths.canonicalize(given) {
        Ok(canonical) => canonical,
        Err(cause) => {
            let failure = path_error(cause, given);
            let invalid_path = failure.code == "invalid_argument";
            push(problems, failure, invalid_path.then_some("/code/path"))?;
            return Ok(Target {
                path: PlanPath {
                    display: path.to_owned(),
                    canonical: path.to_owned(),
                },
                found: PlanFound::None,
                repository: None,
                leftover: None,
            });
        }
    };
    let mut target = Target {
        path: PlanPath {
            display: path.to_owned(),
            canonical: canonical.as_str().to_owned(),
        },
        found: PlanFound::None,
        repository: None,
        leftover: None,
    };
    if !look.inspect {
        return Ok(target);
    }
    // After the registration step the stored evidence stands; the register step checked it, and
    // the registered project is still live (`register_live`).
    if let Some(record) = record
        && look.register_live
    {
        target.found = PlanFound::Repository;
        target.repository = record.plan.repository.clone().map(|repository| {
            let branch = record.plan.branch.clone();
            (repository, branch)
        });
        return Ok(target);
    }
    let repository = match Repository::discover(context, paths, path) {
        Ok(repository) => repository,
        Err(failure) => {
            let invalid_path = failure.code == "invalid_argument";
            push(problems, failure, invalid_path.then_some("/code/path"))?;
            return Ok(target);
        }
    };
    target.found = PlanFound::Repository;
    match registered(service, context, paths, &repository, path, args) {
        Ok(Some(found)) => problems.push(found),
        Ok(None) => {}
        Err(failure) => push(problems, failure, None)?,
    }
    match observe(context.runner, &repository) {
        Ok(seen) => target.repository = Some(seen),
        Err(failure) => push(problems, failure, None)?,
    }
    Ok(target)
}

/// A repository as the plan shows it: its identity, its HEAD commit and its branch (projects.md
/// 7.1). The plan and the registration's own check read it the same way.
pub(crate) fn observe(
    runner: &crate::git::GitRunner,
    repository: &Repository,
) -> Result<(PlanRepository, Option<String>), Error> {
    let cwd = repository.canonical_path.as_path();
    let branch = symbolic_ref(runner, cwd, "HEAD")?
        .map(|name| name.strip_prefix("refs/heads/").unwrap_or(&name).to_owned());
    let head = read(runner, cwd, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    let head = (exit_code(&head.status) == 0)
        .then(|| stdout(&head).map(str::to_owned))
        .transpose()?;
    Ok((
        PlanRepository {
            top_level: repository.canonical_path.as_str().to_owned(),
            top_level_file_id: repository.file_id.as_str().to_owned(),
            common_dir: repository.common_dir.as_str().to_owned(),
            common_dir_file_id: repository.common_dir_file_id.as_str().to_owned(),
            head,
        },
        branch,
    ))
}

/// The author and committer of the first commit (projects.md 3).
/// A missing identity uses the fixed pair. A failed read blocks creation.
fn identity_of(
    context: &GitContext<'_>,
    paths: &dyn Paths,
    problems: &mut Vec<PlanProblem>,
) -> Option<PlanIdentity> {
    let value = |key: &str| -> Result<Option<String>, Error> {
        let arguments = ["config", "--global", "--includes", "--get", key].map(OsString::from);
        let output = run_git_read(context.runner, paths.home(), &arguments)?;
        let location = config_diagnostic(&output.stderr_tail);
        match output.exit_code() {
            Some(0) if location.is_none() => {
                Ok(Some(stdout(&output)?.trim().to_owned()).filter(|value| !value.is_empty()))
            }
            // Git can print warnings or trace output even when the key is simply unset.
            Some(1)
                if location.is_none()
                    && !output
                        .stderr_tail
                        .lines()
                        .any(|line| line.starts_with("error:") || line.starts_with("fatal:")) =>
            {
                Ok(None)
            }
            _ => Err(config_problem(location)),
        }
    };
    let read_both = || -> Result<Option<(String, String)>, Error> {
        Ok(value("user.name")?.zip(value("user.email")?))
    };
    match read_both() {
        Ok(Some((name, email))) => Some(PlanIdentity { name, email }),
        Ok(None) => Some(fallback()),
        Err(failure) if failure.code == "unavailable" => {
            problems.push(problem("unavailable", None, json!({"dependency": "git"})));
            Some(fallback())
        }
        Err(failure) => {
            let failure = if failure.details.get("reason").and_then(Value::as_str)
                == Some("git_config_unreadable")
            {
                failure
            } else {
                config_problem(None)
            };
            problems.push(PlanProblem {
                code: failure.code,
                pointer: None,
                details: failure.details,
            });
            None
        }
    }
}

/// Read only the location from Git's English diagnostic. The config can contain credentials.
fn config_diagnostic(stderr: &str) -> Option<(&str, Option<u32>)> {
    stderr.lines().find_map(|line| {
        let (_, message) = line.split_once(": ")?;
        if let Some((number, file)) = message
            .strip_prefix("bad config line ")
            .and_then(|rest| rest.split_once(" in file "))
            && let Ok(number) = number.parse()
            && !file.is_empty()
        {
            return Some((file, Some(number)));
        }
        let tail = message
            .strip_prefix("unable to access '")
            .or_else(|| message.strip_prefix("unable to read config file '"))?;
        let (file, _) = tail.rsplit_once("': ")?;
        (!file.is_empty()).then_some((file, None))
    })
}

fn config_problem(location: Option<(&str, Option<u32>)>) -> Error {
    let mut details = json!({"reason": "git_config_unreadable"});
    if let Some((file, line)) = location {
        details["file"] = json!(file);
        if let Some(line) = line {
            details["line"] = json!(line);
        }
    }
    error("git_failed", "Git could not read your settings", details)
}

fn fallback() -> PlanIdentity {
    PlanIdentity {
        name: FALLBACK_NAME.to_owned(),
        email: FALLBACK_EMAIL.to_owned(),
    }
}

fn plan_roles(
    service: &Service,
    input: &Input,
    project_id: Option<&str>,
    problems: &mut Vec<PlanProblem>,
) -> Result<Vec<PlanRole>, Error> {
    let args = &input.args;
    let mut roles = Vec::with_capacity(args.roles.len());
    for (index, role) in args.roles.iter().enumerate() {
        let happened = input
            .record
            .as_ref()
            .is_some_and(|record| started(record, &input.admitted, &role.key));
        let account_id = if let Some(choice) = &role.local {
            use crate::agents::opencode::local;
            let result = if role.client != crate::wire::agents::AccountClient::OpenCode2
                || role.account_id.is_some()
                || role.model.is_some()
                || role.effort.is_some()
            {
                Err(local::selection())
            } else {
                local::validate_destination(choice).and_then(|()| {
                    if role.start == CreateStart::Now && !happened {
                        local::available()?;
                        local::preflight(&service.platform, choice)?;
                    }
                    Ok(())
                })
            };
            if let Err(failure) = result {
                push(
                    problems,
                    super::plain(failure),
                    Some(&format!("/roles/{index}/local")),
                )?;
            }
            None
        } else if role.start == CreateStart::Now && !happened {
            resolve(service, role, index, project_id, problems)
        } else {
            role.account_id.clone()
        };
        roles.push(PlanRole {
            local: role.local.clone(),
            key: role.key.clone(),
            title: role.title.clone(),
            client: role.client,
            model: role.model.clone(),
            effort: role.effort.clone(),
            account_id,
            start: role.start,
            standing: role.standing,
            prompt_sha256: role
                .prompt
                .as_ref()
                .map(|prompt| hex(&Sha256::digest(prompt.as_bytes()))),
            introduction_sha256: role
                .introduction
                .as_ref()
                .map(|text| hex(&Sha256::digest(text.as_bytes()))),
        });
    }
    Ok(roles)
}

/// The account a start will use: the given one, else one by the list that the new project will get,
/// else the one `account.resolve` names now. A refusal the start itself would make is a problem
/// (projects.md 2.2 check 3).
fn resolve(
    service: &Service,
    role: &CreateRole,
    index: usize,
    project_id: Option<&str>,
    problems: &mut Vec<PlanProblem>,
) -> Option<String> {
    // Read-only (projects.md 2.1): the gates are read as the store holds them and never refreshed
    // here; an unknown ceiling is read by the launch.
    let account_id = if role.account_id.is_none() && project_id.is_none() {
        listed_account(service, role)
    } else {
        Ok(role.account_id.clone())
    };
    let resolved = account_id
        .and_then(|account_id| {
            service.resolve_account_gated(
                &ResolveArgs {
                    client: role.client,
                    account_id,
                    role_id: None,
                    project_id: project_id.map(str::to_owned),
                },
                crate::accounts::gate::Gates::Skipped,
                false,
            )
        })
        .and_then(|resolved| {
            service
                .plan_start_gates(&resolved.binding.account_id, project_id)
                .map(|()| resolved)
        });
    match resolved {
        Ok(resolved) => Some(resolved.binding.account_id),
        Err(failure) => {
            let (code, details) = if failure.code == ErrorCode::AccountUnusable
                && failure.details.get("reason").and_then(Value::as_str)
                    == Some("client_not_installed")
            {
                (ErrorCode::ClientNotInstalled, client_details(role.client))
            } else {
                (failure.code, failure.details)
            };
            problems.push(PlanProblem {
                code: serde_json::to_value(code)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "internal".to_owned()),
                pointer: Some(format!("/roles/{index}/account_id")),
                details,
            });
            role.account_id.clone()
        }
    }
}

/// The account by the list that the new project will get. `None`: it will get none, and the
/// program's default account serves it.
fn listed_account(
    service: &Service,
    role: &CreateRole,
) -> Result<Option<String>, crate::wire::common::Error<ErrorCode>> {
    let db = service.store_handle().ok_or_else(crate::ipc::internal)?;
    let plan = db.lock().expect("store poisoned").new_project_plan();
    let Some(plan) = plan.map_err(|_| crate::ipc::internal())? else {
        return Ok(None);
    };
    let home = service.platform.paths.home();
    crate::pty::lifecycle::managed_plan::first_account(service, &db, plan, role, home).map(Some)
}

fn client_details(client: AccountClient) -> JsonObject {
    match json!({"client": client}) {
        Value::Object(details) => details,
        _ => JsonObject::new(),
    }
}

fn writes(
    roles: &[&CreateRole],
    facts: &Facts,
    kind: CreationKind,
    root_missing: bool,
    root: &PlanPath,
    target: &Target,
    record: Option<&CreationRecord>,
) -> Vec<PlanWrite> {
    let journal = record.map(|record| &record.steps);
    let commit_recorded = journal.is_some_and(|journal| journal.commit.is_some());
    let done = |substep: &str| journal.is_some_and(|journal| journal.done(substep));
    let state = |done: bool| {
        if done {
            PlanWriteState::Done
        } else {
            PlanWriteState::Pending
        }
    };
    let mut writes = Vec::new();
    let mut push = |step, what, state, path: Option<&str>, key: Option<&str>| {
        writes.push(PlanWrite {
            step,
            what,
            state,
            path: path.map(str::to_owned),
            key: key.map(str::to_owned),
            message: None,
        });
    };
    let leftover = target.leftover;
    if kind != CreationKind::Folder {
        if root_missing {
            push(
                CreationStepName::Folder,
                PlanWriteKind::Root,
                state(done("root")),
                Some(&root.display),
                None,
            );
        }
        push(
            CreationStepName::Folder,
            PlanWriteKind::Dir,
            state(done("dir") || leftover.is_some()),
            Some(&target.path.display),
            None,
        );
    }
    if kind == CreationKind::Clone {
        push(
            CreationStepName::Repository,
            PlanWriteKind::Clone,
            state(done("clone") || matches!(leftover, Some(Leftover::Clone(Evidence::Complete)))),
            Some(&target.path.display),
            None,
        );
    }
    if kind == CreationKind::New {
        push(
            CreationStepName::Repository,
            PlanWriteKind::GitInit,
            state(done("init") || matches!(leftover, Some(Leftover::New { init: true, .. }))),
            Some(&target.path.display),
            None,
        );
        push(
            CreationStepName::Repository,
            PlanWriteKind::Commit,
            state(
                done("commit")
                    || commit_recorded
                    || matches!(leftover, Some(Leftover::New { commit: true, .. })),
            ),
            None,
            None,
        );
    }
    push(
        CreationStepName::Register,
        PlanWriteKind::Register,
        state(facts.register_live),
        Some(&target.path.display),
        None,
    );
    for role in roles {
        push(
            CreationStepName::Roles,
            PlanWriteKind::Role,
            state(done(&format!("role:{}", role.key))),
            None,
            Some(&role.key),
        );
    }
    for role in roles.iter().filter(|role| {
        let substep = format!("start:{}", role.key);
        role.start == CreateStart::Now
            && !journal.is_some_and(|journal| journal.removed.contains(&substep))
    }) {
        push(
            CreationStepName::Start,
            PlanWriteKind::Start,
            state(facts.started.contains(&role.key)),
            None,
            Some(&role.key),
        );
    }
    writes
}
