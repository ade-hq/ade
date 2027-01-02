//! Reserve terminal holders durably before spawning. End a generation only
//! after fencing its output and recording the platform's survivor evidence.

mod client_prompts;
mod codex_rights;
mod codex_storage;
mod gate_restart;
mod gates;
mod handovers;
pub(crate) mod managed_plan;
mod moves;
mod past;
pub(crate) use client_prompts::client_prompts;
pub(crate) use past::list as past_sessions;
mod queued_dispatch;
mod reap;
pub(crate) mod roles;
mod worktree_sandbox;
pub(super) use managed_plan::kept_off::KeptOff;
pub(super) use queued_dispatch::Unanswered;
#[cfg(test)]
pub(crate) use queued_dispatch::fail_dispatch_launch;
pub(crate) use queued_dispatch::watch as watch_dispatch_queue;
pub(super) use roles::First;
pub(crate) use roles::codex_task_start::{
    list as list_codex_task_starts, watch as watch_codex_task_starts,
};
pub(crate) use roles::recovery::{
    ANTIGRAVITY_PROOF, Attempt as RecoveryAttempt, EXTRA_CHARGES_UNANSWERED, KEY_LOCKED,
    NO_RESUME_ACCOUNT, SESSION_OPEN, SIGN_IN_CHECK,
};
pub(crate) use roles::window_close;

pub(super) use gates::Returns;
pub(crate) use gates::{GateClock, GateScope};
pub(crate) use handovers::{
    cleanup as cleanup_handover, recovered_failure as recovered_handover_failure,
};
pub(crate) use moves::paid_elsewhere;
pub(super) use moves::{check_own_account_pays, has_another_payer, payers, pays_now};

use std::{
    collections::HashSet,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use ade_platform::{
    CanonicalPath, Containment, Environment, ExitStatus, LaunchSpec, PlatformError, ProcessTree,
    Settled, Stage, StopReport, UnitState,
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    accounts::{SIGN_IN_MARK, is_account_login, is_account_variable},
    agents::opencode::server::Lease,
    claude::LaunchPlan,
    clients::start,
    homes::codex_process::{self, ProcessStamp, Recorded, Shape},
    ipc::{Receipt, error, internal, not_found, object, operation_view},
    notifications::Language,
    store::{
        AccountRecord, Change, Completion, EndReason, GenerationRecord, GenerationState,
        OperationLookup, OperationProgress, OperationScope, OperationTarget, ProjectRecord,
        SessionEndProof, Store, TerminalRecord, UnitKind, WorktreeRecord, saved_session,
        store_attempt,
    },
    supervisor::{Service, now, project_view},
    wire::{
        JsonObject,
        accounts::{AccountBinding, ResolvedBy, SignInResult},
        agents::{
            AccountClient, AdapterNote, AdapterSessionMode, AdapterVerification, DialogueUpdated,
            LaunchResult, SandboxMode, StopOutcome, StopResult,
        },
        common::{ErrorCode, Size},
        events::{StreamEndReason, SubscriptionData},
        terminals::{
            CloseArgs, CloseOutcome, CloseResult, CreateArgs, Cwd, EnvEntry, RespawnArgs, Shell,
            ShellArgs, State, Survivors, TerminalResult,
        },
        worktrees,
    },
};

use super::{
    Failure, LateCodexLaunch, Manager, Result, Running, Session, Writer, ensure_open,
    expect_generation, invalid,
    output::{Mark, Sink},
    pty_size, store_failure, terminal, wire_failure,
};

const DEFAULT_SIZE: Size = Size {
    cols: 100,
    rows: 30,
};
const MONITOR_INTERVAL: Duration = Duration::from_millis(50);
const RECORD_INTERVAL: Duration = Duration::from_secs(10);
/// How long a tab waits after a failed adapter update, and a timer of the core after a pass that met
/// a held database, from its end. Where another program holds the database, the work has waited for
/// it under the core's store lock, and one that tried again at once would keep that lock from
/// everybody else.
pub(crate) const REFUSED_PAUSE: Duration = Duration::from_secs(1);
/// The pause between two tries for the end of a tab doubles up to this one where no other program is
/// to blame. The tries go on, since a full disk passes too, and a tab whose end is not in the store
/// stands as running.
const LONGEST_END_PAUSE: Duration = Duration::from_secs(60);
const EXIT_DRAIN: Duration = Duration::from_secs(2);
pub(super) type SharedStore = Arc<Mutex<Store>>;

struct Location {
    cwd: CanonicalPath,
    checkout_root: bool,
    project: Option<String>,
    worktree: Option<String>,
    task: Option<String>,
    common_dir: Option<CanonicalPath>,
}

struct Start<'a> {
    cwd: Cwd,
    shell: Option<ShellArgs>,
    env: Vec<EnvEntry>,
    accounts: Accounts,
    project_run: Option<&'a crate::project_run::Launch>,
    target: Target,
}

enum Accounts {
    Past(Box<past::Selection>),
    Disabled,
    Shell(Option<Vec<AccountBinding>>),
    SignIn(AccountBinding),
    CodexSetup(Box<crate::store::codex_task_starts::HeldStart>),
}

enum Target {
    New { title: Option<String>, size: Size },
    Respawn { id: String, generation: u64 },
}

struct Spawn {
    row: TerminalRecord,
    generation: GenerationRecord,
    spec: LaunchSpec,
    role: Option<LaunchPlan>,
    threshold_permission: Option<crate::accounts::gate::threshold::Permission>,
    sandbox: SandboxMode,
    save_sandbox: Option<crate::wire::agents::SandboxPreference>,
    save_profile: Option<crate::wire::agents::RoleProfileInput>,
    trust_project: Option<CanonicalPath>,
    assignment_id: Option<String>,
    unread_dispatch_after_reset: Option<crate::wire::agents::UnreadDispatchAfterReset>,
    sign_in_account: Option<String>,
    owned_key: Option<super::account_key::Route>,
    handover: Option<handovers::SpawnCommit>,
    recovery: Option<roles::recovery::Admission>,
    /// The launch resumes a conversation that adehq copied to another account by the plan.
    plan_copy: bool,
    account_pick: Option<Arc<managed_plan::Pick>>,
    held_payment: Option<roles::codex_task_start::HeldPayment>,
    /// The project whose pause refuses this launch: the person did not ask for it.
    unless_paused: Option<String>,
    /// The owner's rules about models refuse this launch, on an account that no picker weighed.
    unless_banned: Option<managed_plan::Launching>,
    /// Who wrote the launch prompt, when the person did not.
    prompt_from: Option<crate::wire::tasks::TaskActor>,
    /// An unattended continuation whose payer was proved before this spawn.
    admitted_prompt: bool,
    clears_person_stop: Option<(String, String)>,
}

impl Manager {
    pub(crate) fn create(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &CreateArgs,
        accounts: bool,
    ) -> Result<JsonObject> {
        if let Some(source) = &args.resume_past {
            return self.create_past(service, store, receipt, args, source);
        }
        if args.target_account_id.is_some() {
            return Err(invalid("/args/target_account_id"));
        }
        self.start(
            service,
            store,
            receipt,
            Start {
                cwd: args.cwd.clone(),
                shell: args.shell.clone(),
                env: args.env.clone().unwrap_or_default(),
                accounts: shell_accounts(accounts, args.accounts.as_ref())?,
                project_run: None,
                target: Target::New {
                    title: args.title.clone(),
                    size: args.size.unwrap_or(DEFAULT_SIZE),
                },
            },
        )
    }

    pub(crate) fn start_bound(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        run: &crate::project_run::Launch,
    ) -> Result<JsonObject> {
        let shell = run.shell.clone().ok_or_else(|| {
            error(
                ErrorCode::Unavailable,
                "The host shell is unavailable",
                false,
                json!({"dependency": "shell"}),
            )
        })?;
        self.start(
            service,
            store,
            receipt,
            Start {
                cwd: run.cwd.clone(),
                shell: Some(shell),
                env: Vec::new(),
                accounts: Accounts::Disabled,
                project_run: Some(run),
                target: Target::New {
                    title: Some(run.label().into()),
                    size: DEFAULT_SIZE,
                },
            },
        )
    }

    pub(crate) fn respawn(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        args: &RespawnArgs,
        agents: bool,
        accounts: bool,
    ) -> Result<JsonObject> {
        let row = {
            let store = store.lock().expect("store poisoned");
            terminal(&store, &args.terminal_id)?
        };
        let session = self.session(&row)?;
        moves::refuse_moving(&session)?;
        let row = {
            let store = store.lock().expect("store poisoned");
            refuse_role_tab(&store, &args.terminal_id, agents, "agent.relaunch")?;
            if store
                .terminal_run(&args.terminal_id)
                .map_err(store_failure)?
                .is_some()
            {
                return Err(error(
                    ErrorCode::Conflict,
                    "Run this command from the project button",
                    false,
                    json!({"reason":"project_run_tab"}),
                ));
            }
            terminal(&store, &args.terminal_id)?
        };
        self.start(
            service,
            store,
            receipt,
            Start {
                cwd: Cwd::Path { path: row.cwd },
                shell: Some(ShellArgs {
                    program: Some(row.shell.program),
                    args: Some(row.shell.args),
                }),
                env: args.env.clone().unwrap_or_default(),
                accounts: shell_accounts(accounts, args.accounts.as_ref())?,
                project_run: None,
                target: Target::Respawn {
                    id: args.terminal_id.clone(),
                    generation: args.expect_generation,
                },
            },
        )
    }

    pub(crate) fn sign_in(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        account_id: &str,
    ) -> Result<JsonObject> {
        let account =
            service.sign_in_account(&store.lock().expect("store poisoned"), account_id)?;
        // homes.md 1.8: the sign-in process starts under the account's lock, as a role's does, so
        // no projection or trust write is between its process check and its last write.
        let account_lock = service.account_lock(account_id);
        let _held = account_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.start(
            service,
            store,
            receipt,
            Start {
                cwd: Cwd::Path {
                    path: account.canonical.as_str().into(),
                },
                shell: None,
                env: Vec::new(),
                accounts: Accounts::SignIn(AccountBinding {
                    client: account.account.client,
                    account_id: account_id.into(),
                    resolved_by: ResolvedBy::Explicit,
                }),
                project_run: None,
                target: Target::New {
                    title: Some(format!("Sign in to {}", account.account.label)),
                    size: DEFAULT_SIZE,
                },
            },
        )
    }

    pub(crate) fn open_codex_task_setup(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        id: &str,
    ) -> Result<JsonObject> {
        use crate::store::codex_task_starts::State as HeldState;

        let read = |store: &Store| {
            store
                .codex_task_start(id)
                .map_err(store_failure)?
                .filter(|start| {
                    matches!(start.state, HeldState::Waiting | HeldState::Declined)
                        || (start.state == HeldState::Checking
                            && roles::codex_task_start::has_proof_blocker(start))
                })
                .ok_or_else(|| not_found("Codex start", id))
        };
        let start = read(&store.lock().expect("store poisoned"))?;
        let role_turn = self.role_turn(&start.args.project_id, &start.args.role.key);
        let _role = role_turn.lock().expect("role turn poisoned");
        let home_turn = self.role_turn("", &start.home);
        let _home = home_turn.lock().expect("Codex setup poisoned");
        let start = {
            let mut store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let start = read(&store)?;
            if let Some(terminal_id) = store.codex_task_setup(&start).map_err(store_failure)? {
                let row = terminal(&store, &terminal_id)?;
                let receipt = scoped_receipt(receipt, &row, Some(start.task_id));
                let result = object(crate::wire::terminals::TerminalResult {
                    terminal: self.load_view(service, &store, row)?,
                });
                let saved = receipt.admit_completed(
                    &mut store,
                    &progress("finished"),
                    &[],
                    &Completion::Succeeded(result.clone()),
                )?;
                publish_receipt(service, &store, &receipt)?;
                return Ok(saved.unwrap_or(result));
            }
            start
        };
        let account_lock = start.account_id.as_ref().map(|id| service.account_lock(id));
        let _account = account_lock
            .as_ref()
            .map(|lock| lock.lock().expect("account poisoned"));
        let args = if start.scoped {
            let paths = &service.platform.paths;
            let data = paths
                .canonicalize(&paths.dirs().data)
                .map_err(|_| internal())?;
            crate::homes::codex_hooks::session_flags(data.as_path())
        } else {
            Vec::new()
        };
        self.start(
            service,
            store,
            receipt,
            Start {
                cwd: start.cwd.clone(),
                shell: Some(ShellArgs {
                    program: Some(start.program.clone()),
                    args: Some(args),
                }),
                env: Vec::new(),
                accounts: Accounts::CodexSetup(Box::new(start)),
                project_run: None,
                target: Target::New {
                    title: Some("Codex".into()),
                    size: DEFAULT_SIZE,
                },
            },
        )
    }

    fn start(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: &Receipt,
        start: Start<'_>,
    ) -> Result<JsonObject> {
        let env_names = validate_env(&start.env)?;
        if !matches!(start.accounts, Accounts::Disabled)
            && env_names.iter().any(|name| is_account_variable(name))
        {
            return Err(error(
                ErrorCode::InvalidArgument,
                "Choose the account with terminal bindings",
                false,
                json!({"pointer": "/args/env", "reason": "account_variable"}),
            ));
        }
        let sign_in = match &start.accounts {
            Accounts::SignIn(binding) => Some(binding),
            _ => None,
        };
        let codex_setup = match &start.accounts {
            Accounts::CodexSetup(start) => Some(start.as_ref()),
            _ => None,
        };
        let (shell, mut spec) = launch_spec(service, start.shell, sign_in)?;
        let (mut row, task, bindings, common_dir) = {
            let store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let location = resolve_location(service, &store, &start.cwd)?;
            let at = now();
            let (mut row, prior_bindings) = match start.target {
                Target::New { title, size } => (
                    TerminalRecord {
                        id: Uuid::now_v7().to_string(),
                        project_id: None,
                        worktree_id: None,
                        cwd: String::new(),
                        cwd_canonical: location.cwd.clone(),
                        shell,
                        env_names: Vec::new(),
                        title_user: title,
                        size,
                        state: State::Starting,
                        generation: 1,
                        position: 0,
                        created_at: at,
                        updated_at: at,
                        closed_at: None,
                    },
                    None,
                ),
                Target::Respawn { ref id, generation } => {
                    let mut row = terminal(&store, id)?;
                    check_respawn(&row, generation)?;
                    let previous = store.terminal_accounts(id).map_err(store_failure)?;
                    if previous
                        .iter()
                        .any(|binding| is_account_login(binding.client, &row))
                    {
                        return Err(error(
                            ErrorCode::Conflict,
                            "Open a new sign-in tab from the account",
                            false,
                            json!({"state": "sign_in_tab"}),
                        ));
                    }
                    row.generation += 1;
                    (row, Some(previous))
                }
            };
            row.project_id = location.project;
            row.worktree_id = location.worktree;
            row.cwd = location.cwd.as_str().into();
            row.cwd_canonical = location.cwd;
            row.env_names = env_names;
            // The mark that tells this tab from every other tab running the same program.
            if sign_in.is_some() {
                row.env_names.push(SIGN_IN_MARK.into());
            }
            row.state = State::Starting;
            row.updated_at = at;
            let bindings = match &start.accounts {
                Accounts::Past(selection) => selection.bindings(),
                Accounts::Disabled => Vec::new(),
                Accounts::Shell(explicit) => service.shell_bindings(
                    &store,
                    row.project_id.as_deref(),
                    explicit.as_deref(),
                    prior_bindings,
                )?,
                Accounts::SignIn(binding) => vec![binding.clone()],
                Accounts::CodexSetup(start) => start
                    .account_id
                    .iter()
                    .map(|id| AccountBinding {
                        client: AccountClient::Codex,
                        account_id: id.clone(),
                        resolved_by: ResolvedBy::Explicit,
                    })
                    .collect(),
            };
            (row, location.task, bindings, location.common_dir)
        };
        let signing_in = sign_in.is_some();
        let new_tab = row.generation == 1;
        if !signing_in && codex_setup.is_none() {
            service.refresh_shell_bindings(
                store,
                &spec.env,
                &bindings,
                &receipt.request.principal,
            )?;
        }
        let turn = common_dir
            .as_ref()
            .map(|dir| service.repositories.enter(dir))
            .transpose()
            .map_err(crate::ipc::module_error)?;
        pty_size(row.size)?;
        let session = if new_tab {
            self.new_session(&row)
        } else {
            self.session(&row)?
        };
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        self.check_stopping()?;
        let mut receipt = scoped_receipt(receipt, &row, task);
        if let Some(binding) = sign_in {
            receipt.request.target = Some(OperationTarget {
                kind: "account".into(),
                id: binding.account_id.clone(),
            });
        }
        let progress = progress("spawning");
        let generation = spawning(service, &row, Some(&receipt));
        // The copy of a long conversation takes its time, and nobody waits for the store meanwhile.
        let staged = if let Accounts::Past(selection) = &start.accounts {
            selection.stage_for_shell(service, store)
        } else {
            None
        };
        {
            let mut store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            let location = resolve_location(service, &store, &start.cwd)?;
            if location.common_dir != common_dir
                || location.project != row.project_id
                || location.worktree != row.worktree_id
                || location.cwd != row.cwd_canonical
            {
                return Err(error(
                    ErrorCode::Conflict,
                    "The terminal checkout changed while waiting",
                    true,
                    json!({}),
                ));
            }
            if row.generation > 1 {
                let latest = terminal(&store, &row.id)?;
                check_respawn(&latest, row.generation - 1)?;
                row.title_user = latest.title_user;
            } else {
                row.position = store
                    .terminals(row.project_id.as_deref(), false)
                    .map_err(store_failure)?
                    .iter()
                    .filter(|other| other.project_id == row.project_id)
                    .map(|other| other.position)
                    .max()
                    .map_or(0, |position| position + 1);
            }
            if let Some(binding) = sign_in {
                for id in store
                    .account_live_terminals(&binding.account_id)
                    .map_err(store_failure)?
                {
                    if is_account_login(binding.client, &terminal(&store, &id)?) {
                        return Err(error(
                            ErrorCode::Conflict,
                            "A sign-in tab is already active for this account",
                            false,
                            json!({"state": "sign_in_running", "terminal_id": id}),
                        ));
                    }
                }
            }
            let bindings = service.apply_bindings(&store, &mut spec.env, bindings, signing_in)?;
            if let Some(setup) = codex_setup {
                if store
                    .codex_task_start(&setup.op_id)
                    .map_err(store_failure)?
                    .is_none()
                    || (setup.account_id.is_some()
                        && spec.env.get(OsStr::new("CODEX_HOME")) != Some(OsStr::new(&setup.home)))
                {
                    return Err(roles::codex_task_start::changed());
                }
                spec.env.set("CODEX_HOME", &setup.home);
            }
            if let Accounts::Past(selection) = &start.accounts {
                selection.check_shell(service, &store, &row, &mut spec.env, staged)?;
            } else if let Some(session) = saved_session(&row.shell) {
                // A tab that starts again keeps its arguments, and another tab or an agent can have
                // its session by now.
                past::check_free(service, &store, session, &row.id)?;
            }
            for entry in &start.env {
                spec.env.set(&entry.name, &entry.value);
            }
            // Shutdown takes the same map lock to collect the admitted sessions.
            let mut sessions = new_tab.then(|| self.sessions.lock().expect("PTY manager poisoned"));
            self.check_stopping()?;
            let mut changes = vec![
                Change::PutTerminal(&row),
                Change::SetTerminalAccounts(&row.id, &bindings),
                Change::PutGeneration(&generation),
            ];
            if let Some(setup) = codex_setup {
                changes.push(Change::SetCodexTaskSetup {
                    home: &setup.home,
                    revision: &setup.hook_revision,
                    terminal: &row.id,
                });
            }
            let run = start
                .project_run
                .map(|run| run.admission(service, &store, &row))
                .transpose()?;
            if let Some((binding, run)) = &run {
                changes.push(Change::PutRunBinding(&run.project_id, Some(binding)));
                changes.push(Change::PutProjectRun(run));
            }
            if let Some(result) = receipt.admit(&mut store, &progress, &changes)? {
                return Ok(result);
            }
            if let Some(sessions) = sessions.as_mut() {
                sessions.insert(row.id.clone(), session.clone());
            }
            drop(sessions);
            let view = self.load_view(service, &store, row.clone())?;
            let event = if row.generation == 1 {
                SubscriptionData::TerminalAdded { terminal: view }
            } else {
                SubscriptionData::TerminalUpdated { terminal: view }
            };
            service.hub.publish(event, row.project_id.clone());
            publish_receipt(service, &store, &receipt)?;
        }
        drop(turn);

        self.spawn(
            service,
            store,
            Some(&receipt),
            &session,
            Spawn {
                row,
                generation,
                spec,
                role: None,
                sandbox: SandboxMode::Off,
                save_sandbox: None,
                save_profile: None,
                trust_project: None,
                assignment_id: None,
                unread_dispatch_after_reset: None,
                sign_in_account: sign_in.map(|binding| binding.account_id.clone()),
                owned_key: None,
                handover: None,
                recovery: None,
                plan_copy: false,
                account_pick: None,
                held_payment: None,
                unless_paused: None,
                unless_banned: None,
                prompt_from: None,
                admitted_prompt: false,
                clears_person_stop: None,
                threshold_permission: None,
            },
        )
    }

    /// Called under the session's lifecycle lock, after the generation is reserved.
    fn spawn(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        receipt: Option<&Receipt>,
        session: &Arc<Session>,
        Spawn {
            mut row,
            mut generation,
            mut spec,
            mut role,
            threshold_permission,
            sandbox,
            save_sandbox,
            save_profile,
            trust_project,
            assignment_id,
            unread_dispatch_after_reset,
            sign_in_account,
            owned_key,
            mut handover,
            recovery,
            plan_copy,
            account_pick,
            held_payment,
            unless_paused,
            unless_banned,
            prompt_from,
            admitted_prompt,
            clears_person_stop,
        }: Spawn,
    ) -> Result<JsonObject> {
        let signing_in = sign_in_account.is_some();
        let claude_resume = role.as_ref().filter(|plan| {
            plan.generation.binding.client == AccountClient::ClaudeCode
                && plan.generation.binding.session_mode == AdapterSessionMode::Resume
        });
        let ownership_dialog = super::claude_ownership::Ownership::for_launch(
            claude_resume.and_then(|plan| {
                plan.spec.args.windows(2).find_map(|pair| {
                    (pair[0] == "--")
                        .then(|| pair[1].to_str())
                        .flatten()
                        .map(str::to_owned)
                })
            }),
            recovery.is_some() || plan_copy,
        );
        let claude_resume = claude_resume.is_some();
        // homes.md 3.3: a Codex role's launch records its native process N.
        let codex_account = role
            .as_ref()
            .filter(|plan| {
                plan.generation.binding.client == crate::wire::accounts::AccountClient::Codex
            })
            .map(|plan| {
                (
                    plan.recorded["account_id"].as_str().map(str::to_owned),
                    plan.generation.codex_scoped_hooks,
                )
            });
        let launched_program = spec.program.clone();
        let progress = handover.as_ref().map_or_else(
            || progress("spawning"),
            |commit| {
                let mut progress = handovers::handover_progress(&commit.row);
                progress.phase = Some("spawning".into());
                progress
            },
        );
        // Attachments outlive a generation, and the owner may have changed
        // while no process ran: the new generation starts at the size the
        // elected owner wants, not at the one the departed owner left.
        self.elect(service, session);
        let wanted = session.lock_streams().owner_wanted();
        if let Some((wanted, _)) = wanted {
            row.size = wanted;
        }
        let size = pty_size(row.size)?;

        let seq = session.ring.next_generation();
        if row.generation != 1 {
            session
                .lock_streams()
                .mark(seq, Mark::Generation(row.generation));
        }
        {
            let mut streams = session.lock_streams();
            if streams.size != row.size {
                streams.mark(seq, Mark::Size(row.size));
            }
        }
        spec.cwd = row.cwd_canonical.as_path().into();
        spec.tag = format!("{}:{}", row.id, row.generation);
        spec.env.set("ADE_TERMINAL_ID", &row.id);
        spec.env.set("ADE_GENERATION", row.generation.to_string());
        if let Some(id) = &row.project_id {
            spec.env.set("ADE_PROJECT_ID", id);
        }
        if let Some(id) = &row.worktree_id {
            spec.env.set("ADE_WORKTREE_ID", id);
        }
        let project_name = row
            .project_id
            .as_ref()
            .filter(|_| !signing_in)
            .and_then(|id| {
                store
                    .lock()
                    .expect("store poisoned")
                    .project(id)
                    .ok()
                    .flatten()
                    .map(|project| project.name)
            });
        // The same limit still refuses what waits in this dialogue (accounts.md 5.2).
        let limit_left = role
            .as_ref()
            .filter(|plan| super::managed::writes_in_dialogue(&plan.generation))
            .and_then(|plan| {
                let account = plan.recorded["account_id"].as_str();
                let store = store.lock().expect("store poisoned");
                store
                    .limit_left_by(&row.id, &plan.generation, account)
                    .ok()
                    .flatten()
            })
            .and_then(|limit| limit.resets_at);
        let agent = project_name.and_then(|project| {
            let legacy_title = row.title_user.as_deref().and_then(|title| {
                crate::role_titles::alias(title)?;
                store
                    .lock()
                    .expect("store poisoned")
                    .legacy_tab_title(&row.id, title)
                    .ok()
                    .flatten()
            });
            crate::notifications::Agent::launch(
                service,
                &row,
                project,
                &mut spec,
                seq,
                (
                    role.is_some(),
                    role.as_ref().is_some_and(|plan| {
                        plan.generation
                            .binding
                            .notes
                            .contains(&crate::wire::agents::AdapterNote::ManagedDialogue)
                    }),
                ),
                legacy_title,
            )
        });

        use crate::ipc::control::callers::{Child, SandboxGeneration, cli_environment};
        if !signing_in {
            cli_environment(&service.platform.paths.dirs().data, &mut spec.env);
        }
        let contained = real_sandbox(service, sandbox);
        let mut inner_pid = None;
        let mut opencode = None;
        let mut server = None;
        let mut managed_runtime = None;
        let child = role
            .as_mut()
            .map_or(Ok(()), |plan| {
                let directory = generation_directory(service, &row);
                if service.skip_folder_trust()
                    && let Some(project) = trust_project.as_ref()
                {
                    prepare_folder_trust(service, plan, &mut spec, &directory, project.as_path())?;
                }
                // The child's environment is final here: settle how the status line names ADE.
                // The launch is already stored, or a handover stores the prepared one.
                if let Some(note) = plan.choose_status_line(&service.platform, &spec.env) {
                    let noted = match &mut handover {
                        Some(commit) => commit.prepared.add_note(note),
                        None => store.lock().expect("store poisoned").add_launch_note(
                            &row.id,
                            row.generation,
                            note,
                        ),
                    };
                    noted.map_err(crate::store::dispatch_journal::at!())?;
                }
                plan.write_settings(&service.platform, &directory)
                    .map_err(|_| {
                        error(
                            ErrorCode::SpawnFailed,
                            "Could not write agent settings",
                            false,
                            json!({"platform_code": "agent_settings"}),
                        )
                    })
            })
            .and_then(|()| {
                // A role's launch asked this when it was planned.
                if role.is_none() && agent.as_ref().is_some_and(|agent| agent.has_hook()) {
                    crate::agents::own_program::forwarder(service)?;
                }
                // Test build only: the spawn fails, as a missing program would (projects.md 7.2).
                if crate::projects::create::fault::fails("spawn") {
                    return Err(error(
                        ErrorCode::SpawnFailed,
                        "The terminal could not start",
                        false,
                        json!({"platform_code": "test_fault"}),
                    ));
                }
                Ok(())
            })
            .and_then(|()| {
                // Recheck the admitted recovery before preparing the process and its control role.
                if let Some(admission) = &recovery {
                    let store = store.lock().expect("store poisoned");
                    admission.recheck_before_spawn(service, &store)?;
                }
                if let Some(project) = &unless_paused {
                    let store = store.lock().expect("store poisoned");
                    managed_plan::refuse_paused(service, &store, project)?;
                }
                if let Some(launching) = &unless_banned {
                    let store = store.lock().expect("store poisoned");
                    launching.check(service, &store)?;
                }
                if let Some(pick) = &account_pick {
                    let admitted_at = role
                        .as_ref()
                        .filter(|plan| {
                            plan.generation.binding.session_mode
                                == crate::wire::agents::AdapterSessionMode::New
                        })
                        .map(|_| generation.started_at);
                    let store = store.lock().expect("store poisoned");
                    let account = pick.recheck_admitted(service, &store, admitted_at)?;
                    drop(store);
                    let previous = role
                        .as_ref()
                        .and_then(|plan| plan.generation.previous.as_ref());
                    pick.check_billing(service, &account, &spec, previous)?;
                }
                let profile = if let Some(plan) = &role {
                    store
                        .lock()
                        .expect("store poisoned")
                        .launch_profile(plan)
                        .map_err(crate::store::dispatch_journal::at!())?
                } else {
                    crate::claude::ProfileScope::Unscoped
                };
                let check_profile = || {
                    profile.require_current().map_err(|_| {
                        let Some(id) = role
                            .as_ref()
                            .and_then(|plan| plan.recorded["account_id"].as_str())
                            .filter(|id| !id.is_empty())
                        else {
                            return internal();
                        };
                        error(
                            ErrorCode::AccountUnusable,
                            "The selected account profile changed before launch",
                            false,
                            json!({"account_id": id, "reason": "home_missing"}),
                        )
                    })
                };
                check_profile()?;
                // The mounts name the account home, so it is checked before and after they are built.
                let (mounts, sandbox) = if contained {
                    let plan = role.as_ref().ok_or_else(internal)?;
                    let prepared = prepare_sandbox(service, store, &row, plan, &mut spec)?;
                    check_profile()?;
                    (
                        Some(prepared.profile),
                        Some(SandboxGeneration {
                            _proxy: prepared.proxy,
                        }),
                    )
                } else {
                    (None, None)
                };
                #[cfg(test)]
                if let Some(started) = super::tests_hook::started_server(row.project_id.as_deref())
                {
                    server = Some(started);
                    return Err(roles::opencode_refused(
                        crate::agents::opencode::server::Refusal::Server,
                    ));
                }
                // The capability is made before the first process of the generation, OpenCode's
                // server, which is asked before the tab starts (control.md 3.2).
                let mut role_start = match &role {
                    Some(plan) => Some(service.control_roles.prepare(
                        service,
                        &generation_directory(service, &row),
                        (
                            &plan.generation.binding.role_id,
                            row.project_id.as_deref().ok_or_else(internal)?,
                            &row.id,
                            row.generation,
                        ),
                        &mut spec,
                    )?),
                    None => None,
                };
                if let Some(plan) = role.as_ref().filter(|plan| {
                    plan.generation.binding.client == crate::wire::agents::AccountClient::OpenCode2
                }) {
                    let attached = crate::agents::opencode::server::attach(
                        &service.platform,
                        &mut spec,
                        plan,
                        &mut server,
                        role_start.as_mut().ok_or_else(internal)?,
                    )
                    .and_then(|attached| {
                        crate::agents::opencode::monitor::Monitor::start(attached)
                            .map_err(Into::into)
                    })
                    .map_err(|cause| {
                        use crate::agents::opencode::server::Refusal;
                        match plan.recorded["local"]["model"].as_str() {
                            // Neither says anything of the model.
                            Some(model)
                                if !matches!(cause, Refusal::LocalKey | Refusal::Server) =>
                            {
                                crate::agents::opencode::local::route(model)
                            }
                            _ => roles::opencode_refused(cause),
                        }
                    })?;
                    if plan.recorded.get("local").is_some() {
                        attached.watch_local();
                    }
                    opencode = Some(attached);
                }
                let mut spawn = |spec: &LaunchSpec| {
                    // The last step: the records above keep the program as it was found.
                    let spec = &*start::expand(&service.platform, spec).map_err(spawn_failure)?;
                    if let Some(held) = &held_payment {
                        held.recheck(service, &store.lock().expect("store poisoned"))?;
                    }
                    if let Some(plan) = role.as_ref().filter(|plan| {
                        plan.generation
                            .binding
                            .notes
                            .contains(&AdapterNote::ManagedDialogue)
                    }) {
                        use crate::agents::managed::{Queue, Runtime, queue_path};
                        let session = plan
                            .generation
                            .binding
                            .session
                            .id
                            .as_deref()
                            .ok_or_else(internal)?;
                        let session_id = Uuid::parse_str(session).map_err(|_| internal())?;
                        let paths = service.platform.paths.as_ref();
                        let path = queue_path(paths, &row.id, session_id);
                        let mut queue = Queue::open(&path).map_err(|_| internal())?;
                        check_profile()?;
                        let transcript = crate::agents::claude::Transcript::find_for(
                            plan.generation.binding.client,
                            &plan.generation.home,
                            session,
                        );
                        check_profile()?;
                        let transcript = transcript.map_err(|_| internal())?;
                        queue.recover(transcript.as_ref().map(|record| record.path.as_path()));
                        let initial = plan
                            .managed_prompt
                            .as_ref()
                            .and_then(|prompt| queue.insert_initial(prompt, prompt_from.clone()));
                        let (child, mut runtime) = Runtime::spawn(
                            &service.platform,
                            spec,
                            size,
                            session.into(),
                            path,
                            queue,
                            None,
                        )
                        .map_err(spawn_failure)?;
                        if admitted_prompt && let Some(id) = initial {
                            runtime.admit_initial(id);
                        }
                        if assignment_id.is_some()
                            && let Some(id) = initial
                        {
                            runtime.watch_initial(id);
                        }
                        runtime.hold(limit_left);
                        managed_runtime = Some(runtime);
                        return Ok(child);
                    }
                    service
                        .platform
                        .pty
                        .spawn(spec, size, Arc::new(Sink(session.ring.clone())))
                        .map(Child::from)
                        .map_err(spawn_failure)
                };
                // Wrap after control_roles supplies the final capability path.
                let mut launch = |spec: &LaunchSpec| {
                    let Some(mounts) = &mounts else {
                        return spawn(spec);
                    };
                    let launcher = &service.platform.sandbox;
                    let wrapped = launcher
                        .wrap(spec, mounts)
                        .map_err(|_| sandbox_error("Could not build the Bubblewrap launch"))?;
                    let child =
                        spawn(&wrapped).map_err(|_| sandbox_error("Could not start Bubblewrap"))?;
                    inner_pid = launcher
                        .confirm(&wrapped, child.tree.as_ref())
                        .map_err(|_| {
                            let _ = child.control.close(Duration::ZERO);
                            sandbox_error(
                                "Check Bubblewrap mount permissions and the client executable",
                            )
                        })?;
                    Ok(child)
                };
                match role_start {
                    Some(start) => start.tab(&spec, sandbox, launch),
                    None => launch(&spec),
                }
            });
        let child = match child {
            Ok(child) => child,
            Err(mut failure) => {
                tracing::warn!(
                    terminal = %row.id,
                    generation = row.generation,
                    code = %crate::log::wire(&failure.code),
                    "terminal spawn failed"
                );
                if contained {
                    finish_sandbox(service, &row.id, row.generation);
                }
                failure.admitted = true;
                let at = now();
                row.state = State::Exited;
                row.updated_at = at;
                generation.state = GenerationState::Ended;
                generation.end_reason = Some(EndReason::SpawnFailed);
                generation.ended_at = Some(at);
                generation.final_seq = Some(seq);
                // The launch can fail after its private server started.
                drop(opencode.take());
                if let Some(left) = server.as_mut().and_then(Lease::end) {
                    generation.unit_kind = unit_kind(left.tree.containment());
                    generation.tree = Some(left.record);
                    generation.survivors = Survivors::Possible;
                    self.keep(&row.id, row.generation, vec![left.tree]);
                }
                let gone = generation.survivors == Survivors::None;
                if server.is_some() {
                    // The server ran as the role: what is left of it stays the role's.
                    service
                        .control_roles
                        .end(service, &row.id, row.generation, gone);
                }
                let mut store = store.lock().expect("store poisoned");
                if let Some(mut adapter) = store
                    .claude_generation(&row.id, row.generation)
                    .map_err(crate::store::dispatch_journal::at!())?
                {
                    adapter.end_unstarted(at);
                    store
                        .save_claude(&row.id, &adapter)
                        .map_err(crate::store::dispatch_journal::at!())?;
                    if gone {
                        store.clean_claude_directory(
                            &service.platform.paths.dirs().state,
                            &row.id,
                            row.generation,
                        );
                    }
                    publish_role(
                        service,
                        &store,
                        row.project_id.as_deref(),
                        &adapter.binding.role_id,
                    );
                }
                let since = store
                    .task_max_event()
                    .map_err(crate::store::dispatch_journal::at!())?;
                let mut changes = vec![
                    Change::PutTerminal(&row),
                    Change::PutGeneration(&generation),
                ];
                let run = crate::project_run::finish(
                    &store,
                    &generation,
                    Some("spawn_failed".into()),
                    || session.ring.diagnostic_tail(),
                )?;
                crate::project_run::changes(&run, &mut changes);
                if let Some(commit) = &mut handover {
                    if gone {
                        store.clean_claude_directory(
                            &service.platform.paths.dirs().state,
                            &row.id,
                            row.generation,
                        );
                    }
                    handovers::fail(&mut commit.row, &failure);
                    changes.push(Change::PutHandover(&commit.row));
                }
                if let Some(receipt) = receipt {
                    settle(
                        &mut store,
                        receipt,
                        &progress,
                        &Completion::Failed(wire_failure(failure.clone())),
                        &changes,
                    )?;
                } else {
                    store
                        .apply(&changes)
                        .map_err(crate::store::dispatch_journal::at!())?;
                }
                if let Some(commit) = &handover {
                    publish_role(
                        service,
                        &store,
                        row.project_id.as_deref(),
                        &commit.row.role_id,
                    );
                }
                crate::tasks::publish(service, &store, since);
                crate::tasks::mail::flush(service, &store);
                self.publish_updated(service, &store, row)?;
                if let Some(receipt) = receipt {
                    publish_receipt(service, &store, receipt)?;
                }
                return Err(failure);
            }
        };
        #[cfg(test)]
        if let Some(lease) = super::tests_hook::server_for_record(row.project_id.as_deref()) {
            server = Some(lease);
        }
        // Test build only: the platform created a role's process and neither
        // its result nor its tree is recorded yet (recovery.md, lost spawn
        // result). The point names the generation it spawned.
        #[cfg(feature = "test-loopback")]
        if role.is_some() {
            crate::projects::create::fault::point(&format!("role_spawned_{}", row.generation));
        }
        generation.process = Some(child.tree.identity().clone());
        generation.tree = child.tree.record().ok();
        generation.unit_kind = unit_kind(child.tree.containment());
        {
            let mut kind = service.unit_kind.lock().expect("containment kind poisoned");
            if *kind == UnitKind::Unknown {
                *kind = generation.unit_kind;
            }
        }
        generation.state = GenerationState::Running;
        tracing::info!(
            terminal = %row.id,
            generation = row.generation,
            pid = child.tree.identity().pid,
            "terminal spawned"
        );
        let spawned_at = now();
        let launch = role.as_ref().map(|plan| {
            generation.started_at = spawned_at;
            let mut launch = super::launch_state::Launch::new(
                generation.n,
                plan.generation.binding.client,
                plan.generation.prompt_passed(),
                spawned_at,
                Instant::now(),
            );
            if assignment_id.is_some() && plan.generation.prompt_passed() {
                launch.watch_dispatch();
            }
            launch
        });
        let launch_view = launch.as_ref().map(|launch| launch.view(Instant::now()));
        // From the launch, since a handover stores the account of its new session only later. Before the
        // first message, so that nothing which comes during its work counts as there from the start.
        let payer = super::brought_back::Payer::at_start(
            service,
            &store.lock().expect("store poisoned"),
            role.as_ref()
                .and_then(|plan| plan.recorded["account_id"].as_str()),
            row.cwd_canonical.as_path(),
        );
        if let Some(monitor) = &opencode
            && let Some(message) = role.as_ref().and_then(|plan| plan.managed_prompt.clone())
        {
            monitor.send_first(message);
        }
        *session
            .threshold_permission
            .lock()
            .expect("PTY threshold permission poisoned") =
            threshold_permission.map(|permission| (row.generation, permission));
        let process = Arc::new(Running {
            opencode: Mutex::new(opencode),
            server: Mutex::new(server),
            managed: Mutex::new(managed_runtime),
            codex_role: codex_account.is_some(),
            codex_native: Default::default(),
            generation: row.generation,
            tag: spec.tag.clone(),
            tree: child.tree,
            control: child.control,
            writer: Writer::start(
                child.input,
                service.limits.input_queue_bytes as usize,
                spec.tag,
                service.platform.trace.clone(),
                self.wait_changed.clone(),
            ),
            resize: Mutex::new(()),
            resize_unsettled: false.into(),
            agent,
            claude_resume,
            ownership_dialog: Mutex::new(ownership_dialog),
            adapter_dirty: false.into(),
            dialogue: Mutex::default(),
            hand_session: (role.is_none() && sign_in_account.is_none()).then(Default::default),
            turn_end: Mutex::new(None),
            return_stop: Mutex::default(),
            launch: Mutex::new(launch),
            last_task_report: std::sync::atomic::AtomicI64::new(0),
            turn_processes: Default::default(),
            open_wait: Mutex::new(super::open_wait::OpenWait::new(
                role.as_ref()
                    .is_some_and(|plan| plan.generation.prompt_passed()),
            )),
            mail_wake: Default::default(),
            payer,
            gate_pending: false.into(),
            start_bound_move: false.into(),
            returns: Mutex::default(),
            end_started: false.into(),
            ending: Mutex::default(),
            told: Mutex::default(),
            owed_reports: Mutex::default(),
            sign_in_account,
            owned_key,
        });
        row.state = State::Running;
        row.updated_at = spawned_at;
        let db = store;
        let result = {
            let mut store = store.lock().expect("store poisoned");
            // Rename can run while the shell is spawning.
            row.title_user = terminal(&store, &row.id)?.title_user;
            let refusal_anchor = role.as_ref().and_then(|plan| {
                let role = store
                    .role(&plan.generation.binding.role_id)
                    .ok()
                    .flatten()?;
                store
                    .refusal_anchor(&role.project_id, &role.key)
                    .ok()
                    .flatten()
                    .filter(|anchor| anchor != &role.id)
            });
            let settled = if let Some(commit) = &mut handover {
                if let Some(control) = &mut commit.role.control {
                    control.launch = launch_view;
                }
                self.record_handover(service, &mut store, receipt, &row, &generation, commit)
            } else {
                let role_plan = &role;
                let mut view =
                    self.view_with_generation(service, &store, row.clone(), &generation, None)?;
                view.refused_starts.retain(|line| {
                    line.new_role.is_some()
                        || line
                            .generation
                            .is_some_and(|generation| generation >= row.generation)
                });
                view.sync_refused_start_wait();
                let mut changes = vec![
                    Change::PutGeneration(&generation),
                    Change::PutTerminal(&row),
                ];
                if let Some((role, operation)) = &clears_person_stop {
                    changes.push(Change::ClearPersonStop(role, operation));
                }
                let result = if signing_in {
                    object(SignInResult {
                        terminal_id: row.id.clone(),
                    })
                } else if let Some(agent) = &view.agent
                    && receipt.is_none_or(|receipt| receipt.request.op != "terminal.create")
                {
                    let mut role = store
                        .role(&agent.role_id)
                        .map_err(crate::store::dispatch_journal::at!())?
                        .ok_or_else(internal)?;
                    if let Some(preference) = &save_sandbox {
                        role.sandbox = Some(preference.mode);
                        role.updated_at = crate::supervisor::timestamp(row.updated_at);
                        let id = &role_plan
                            .as_ref()
                            .ok_or_else(internal)?
                            .generation
                            .binding
                            .role_id;
                        changes.push(Change::SetRoleSandbox(id, preference, row.updated_at));
                    }
                    // Over what is saved now: the owner can change it while the client starts.
                    if let Some(profile) = role.patch_profile(save_profile) {
                        role.updated_at = crate::supervisor::timestamp(row.updated_at);
                        let id = &role_plan
                            .as_ref()
                            .ok_or_else(internal)?
                            .generation
                            .binding
                            .role_id;
                        changes.push(Change::SetRoleProfile(id, profile, row.updated_at));
                    }
                    if let Some(control) = &mut role.control {
                        control.launch = launch_view;
                    }
                    object(LaunchResult {
                        role,
                        terminal: view,
                        handover: None,
                        r#move: None,
                        assignment_id,
                        unread_dispatch_after_reset,
                    })
                } else {
                    object(TerminalResult { terminal: view })
                };
                match receipt {
                    Some(receipt) => settle(
                        &mut store,
                        receipt,
                        &progress,
                        &Completion::Succeeded(result.clone()),
                        &changes,
                    ),
                    None => store
                        .apply(&changes)
                        .map_err(crate::store::dispatch_journal::at!()),
                }
                .map(|()| result)
            };
            let result = match settled {
                Ok(result) => result,
                Err(cause) => {
                    drop(store);
                    service
                        .control_roles
                        .revoke(service, &row.id, row.generation);
                    let mut end = stop_generation(&process, Duration::ZERO);
                    let tab_left = !end.stop.unit.proves_empty();
                    let _ = end_server(&process, &mut end);
                    if end.stop.unit.proves_empty() {
                        service
                            .control_roles
                            .end(service, &row.id, row.generation, true);
                    } else {
                        let server = process.server.lock().expect("OpenCode server poisoned");
                        let server_tree = server.as_ref().map(Lease::tree);
                        if !tab_left && let Some(tree) = &server_tree {
                            generation.unit_kind = unit_kind(tree.containment());
                        }
                        let trees = tab_left
                            .then(|| process.tree.clone())
                            .into_iter()
                            .chain(server_tree)
                            .collect();
                        drop(server);
                        self.keep(&row.id, row.generation, trees);
                        let at = now();
                        row.state = State::Exited;
                        row.updated_at = at;
                        apply_end(
                            &mut generation,
                            &end,
                            EndReason::SpawnFailed,
                            session.ring.head(),
                            at,
                        );
                        // The running record failed. The ended record lets recheck find the trees.
                        if db
                            .lock()
                            .expect("store poisoned")
                            .apply(&[
                                Change::PutGeneration(&generation),
                                Change::PutTerminal(&row),
                            ])
                            .is_err()
                        {
                            service.trace("terminal.failed_start_survivors_not_recorded");
                        }
                    }
                    return Err(cause);
                }
            };
            *session.running.lock().expect("PTY generation poisoned") = Some(process.clone());
            if let Some(account) = codex_account {
                let pty_root = process.tree.identity();
                let root = inner_pid.unwrap_or(pty_root.pid);
                // Reuse the spawn record's stamp of the confirmed sandbox inner process.
                // If it was missed, the poll still runs but a late hook cannot qualify R.
                let identity = if root == pty_root.pid {
                    Some(pty_root)
                } else {
                    generation
                        .tree
                        .as_ref()
                        .and_then(|tree| tree.members.iter().find(|member| member.pid == root))
                };
                record_codex(
                    service,
                    &process,
                    &row.id,
                    launched_program,
                    root,
                    identity.and_then(|identity| identity.started.parse().ok()),
                    account,
                );
            }
            self.publish_updated(service, &store, row.clone())?;
            if let Some(anchor) = refusal_anchor {
                self.publish_refusal(service, &store, &anchor);
            }
            if let Some(plan) = &role {
                if let Some(project) = row.project_id.as_deref()
                    && crate::project_run::pickup(service, &mut store, project).is_err()
                {
                    service.trace("project.run.mail_pickup_failed");
                }
                publish_role(
                    service,
                    &store,
                    row.project_id.as_deref(),
                    &plan.generation.binding.role_id,
                );
            }
            publish_project(service, &store, row.project_id.as_deref());
            if let Some(receipt) = receipt {
                publish_receipt(service, &store, receipt)?;
            }
            result
        };
        // Attachments outlive a generation: the owner's wanted size, which
        // may be another view's after the old owner left, is the new PTY's.
        self.settle(service, store, session);
        watch(service.clone(), store.clone(), session.clone(), process);
        self.watch_gates(service, &row.id, generation.n);
        Ok(result)
    }

    fn record_handover(
        &self,
        service: &Service,
        store: &mut Store,
        receipt: Option<&Receipt>,
        row: &TerminalRecord,
        generation: &GenerationRecord,
        commit: &mut handovers::SpawnCommit,
    ) -> Result<JsonObject> {
        use crate::wire::agents::{AdapterHandoverPhase, HandoverConfirmResult};
        handovers::end(&mut commit.row, AdapterHandoverPhase::Done);
        let mut changes = vec![
            Change::PutGeneration(generation),
            Change::PutTerminal(row),
            Change::PutRole(&commit.role, row.updated_at),
            Change::PutClaudeLaunch(&commit.prepared),
            Change::PutHandover(&commit.row),
        ];
        if let Some(preference) = &commit.row.request.sandbox {
            changes.push(Change::SetRoleSandbox(
                &commit.role.id,
                preference,
                row.updated_at,
            ));
        }
        if commit.row.request.profile.is_some() {
            changes.push(Change::SetRoleProfile(
                &commit.role.id,
                commit.role.profile.unwrap_or_default(),
                row.updated_at,
            ));
        }
        changes.extend(commit.choice.change(
            &commit.role.id,
            commit.account.as_ref(),
            commit.saves_account,
        ));
        let result = |store: &Store| {
            let mut role =
                store
                    .role(&commit.role.id)?
                    .ok_or(crate::store::StoreError::InvalidData(
                        "handover role is missing",
                    ))?;
            if let (Some(control), Some(committed)) = (&mut role.control, &commit.role.control) {
                control.launch = committed.launch.clone();
            }
            let handover = commit.row.stored_view();
            if commit.row.confirm_op_id.is_some() {
                return Ok(object(HandoverConfirmResult { role, handover }));
            }
            let generations = store.generations(Some(&row.id))?;
            let terminal = self.view(service, store, row.clone(), &generations)?;
            Ok(object(LaunchResult {
                role,
                terminal,
                handover: Some(handover),
                r#move: None,
                assignment_id: None,
                unread_dispatch_after_reset: None,
            }))
        };
        if let Some(receipt) = receipt {
            store.complete_operation(
                receipt.request.op_id,
                &handovers::handover_progress(&commit.row),
                now(),
                &changes,
                result,
            )
        } else {
            store.apply(&changes).and_then(|()| result(store))
        }
        .map_err(store_failure)
    }

    pub(crate) fn close(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        receipt: &Receipt,
        args: &CloseArgs,
        agents: bool,
    ) -> Result<JsonObject> {
        let row = terminal(&store.lock().expect("store poisoned"), &args.terminal_id)?;
        let session = self.session(&row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let (receipt, row, progress) = {
            let mut store = store.lock().expect("store poisoned");
            if let Some(result) = receipt.check(&*store)? {
                return Ok(result);
            }
            refuse_role_tab(&store, &session.id, agents, "role.remove")?;
            let row = terminal(&store, &session.id)?;
            expect_generation(row.generation, args.expect_generation)?;
            let receipt = scoped_receipt(receipt, &row, None);
            let progress = progress("closing");
            if let Some(result) = receipt.admit(&mut store, &progress, &[])? {
                return Ok(result);
            }
            publish_receipt(service, &store, &receipt)?;
            (receipt, row, progress)
        };
        let process = session.running();
        let sign_in_account = process
            .as_ref()
            .and_then(|process| process.sign_in_account.clone());
        let keep_output = receipt.request.op == "project.run.stop";
        let already_exited = keep_output
            && process
                .as_ref()
                .is_some_and(|process| matches!(process.tree.try_wait(), Ok(Some(_))));
        let ended = process.as_ref().map(|process| {
            let grace = args
                .grace_ms
                .map_or(self.grace, |ms| Duration::from_millis(u64::from(ms)));
            let end = stop_generation(process, grace);
            service.control_roles.end(
                service,
                &row.id,
                process.generation,
                end.stop.unit.proves_empty(),
            );
            end
        });
        let (generation, outcome) = match ended {
            Some(end) => {
                let outcome = if already_exited {
                    CloseOutcome::AlreadyExited
                } else if end.stop.forced {
                    CloseOutcome::Forced
                } else {
                    CloseOutcome::Graceful
                };
                (Some(end), outcome)
            }
            None if row.state == State::Closed => (None, CloseOutcome::AlreadyClosed),
            None if row.state == State::Exited || row.state == State::Lost => {
                (None, CloseOutcome::AlreadyExited)
            }
            None => (None, CloseOutcome::SpawnFailed),
        };
        let final_seq = {
            let mut streams = session.lock_streams();
            self.pump(service, &session, &mut streams);
            session.ring.head()
        };
        let mut store = store.lock().expect("store poisoned");
        let mut row = terminal(&store, &session.id)?;
        let mut generations = store.generations(Some(&row.id)).map_err(store_failure)?;
        let at = now();
        let mut changed_generation = None;
        if let Some(end) = generation
            && let Some(current) = generations.iter_mut().find(|item| item.n == row.generation)
        {
            let reason = if already_exited {
                EndReason::Exited
            } else {
                EndReason::Closed
            };
            apply_end(current, &end, reason, final_seq, at);
            let process = process.expect("the stopped generation is still retained");
            self.remember(&session, current, process);
            changed_generation = Some(current.clone());
        }
        let already_closed = row.state == State::Closed;
        if keep_output && changed_generation.is_some() {
            row.state = State::Exited;
            row.updated_at = at;
        } else if !keep_output && !already_closed {
            row.state = State::Closed;
            row.updated_at = at;
            row.closed_at = Some(at);
        }
        let mut view = self
            .view(service, &store, row.clone(), &generations)
            .map_err(store_failure)?;
        if !keep_output {
            view.attached = 0;
        }
        let result = object(CloseResult {
            terminal: view.clone(),
            outcome,
        });
        let mut changes = vec![Change::PutTerminal(&row)];
        if let Some(current) = &changed_generation {
            changes.push(Change::PutGeneration(current));
        }
        let run = changed_generation
            .as_ref()
            .map(|generation| {
                crate::project_run::finish(&store, generation, None, || {
                    session.ring.diagnostic_tail()
                })
            })
            .transpose()?
            .flatten();
        crate::project_run::changes(&run, &mut changes);
        settle(
            &mut store,
            &receipt,
            &progress,
            &Completion::Succeeded(result.clone()),
            &changes,
        )?;
        if keep_output {
            if changed_generation.is_some() {
                self.publish_updated(service, &store, row)?;
                publish_exit(service, &view, final_seq);
            }
            crate::tasks::mail::flush(service, &store);
            publish_receipt(service, &store, &receipt)?;
            self.wait_changed.notify_waiters();
            return Ok(result);
        }
        if !already_closed {
            if changed_generation.is_some() {
                publish_exit(service, &view, final_seq);
            }
            crate::tasks::status::terminal_removed(service, &store, &row.id);
            service.hub.publish(
                SubscriptionData::TerminalRemoved {
                    terminal_id: row.id.clone(),
                },
                row.project_id.clone(),
            );
            publish_project(service, &store, row.project_id.as_deref());
        }
        publish_receipt(service, &store, &receipt)?;
        session
            .lock_streams()
            .end(&service.hub, StreamEndReason::Closed, final_seq);
        // Keep the session until the end of this critical section. A request
        // already holding it sees the closed row and cannot start a generation.
        self.sessions
            .lock()
            .expect("PTY manager poisoned")
            .remove(&row.id);
        self.wait_changed.notify_waiters();
        drop(store);
        drop(_fence);
        if let Some(id) = sign_in_account {
            service.refresh_sign_in(&id);
        }
        Ok(result)
    }

    /// What `recheck` asks until every tree of the ended generation is proved gone.
    fn keep(&self, terminal: &str, generation: u64, trees: Vec<Arc<dyn ProcessTree>>) {
        self.survivors
            .lock()
            .expect("PTY survivors poisoned")
            .insert((terminal.to_owned(), generation), trees);
    }

    fn remember(&self, session: &Session, generation: &GenerationRecord, process: Arc<Running>) {
        if generation.survivors == Survivors::Possible {
            let server = process.server.lock().expect("OpenCode server poisoned");
            let trees = std::iter::once(process.tree.clone())
                .chain(server.as_ref().map(Lease::tree))
                .collect();
            self.keep(&session.id, generation.n, trees);
        }
        session
            .running
            .lock()
            .expect("PTY generation poisoned")
            .take();
    }

    pub(super) fn finalize(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        process: Arc<Running>,
        exit: (EndReason, Option<ExitStatus>, Duration),
        stop_receipt: Option<(&Receipt, &OperationProgress)>,
    ) -> Result<Option<JsonObject>> {
        self.finalize_with(
            service,
            store,
            session,
            process,
            exit,
            EndWriter::Other(stop_receipt),
        )
    }

    fn finalize_with(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        process: Arc<Running>,
        exit: (EndReason, Option<ExitStatus>, Duration),
        writer: EndWriter<'_>,
    ) -> Result<Option<JsonObject>> {
        let (reason, status, grace) = exit;
        self.finish_generation(
            service,
            store,
            session,
            &process,
            || {
                let end = if let Some(status) = status
                    && session.ring.is_closed()
                    && process.tree.unit().is_ok_and(|unit| unit.proves_empty())
                {
                    process.control.detach_output();
                    process.writer.stop();
                    End {
                        tree: process.tree.record().ok(),
                        stop: StopReport {
                            root: status,
                            forced: false,
                            unit: UnitState::Empty,
                        },
                    }
                } else {
                    stop_generation(&process, grace)
                };
                StoppedGeneration {
                    end,
                    reason,
                    record_drain: false,
                    continue_gate: false,
                }
            },
            writer,
        )
    }

    fn finish_generation(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        process: &Arc<Running>,
        stopped: impl FnOnce() -> StoppedGeneration,
        writer: EndWriter<'_>,
    ) -> Result<Option<JsonObject>> {
        let kept = process.ending.lock().expect("PTY end poisoned").take();
        #[cfg(test)]
        if kept.is_some() {
            super::tests_hook::passes("after taking retained end", &session.id);
        }
        let mut ending = kept.unwrap_or_else(|| {
            let stopped = stopped();
            process.end_started.store(true, Ordering::Release);
            #[cfg(test)]
            super::tests_hook::passes("after stopping before end write", &session.id);
            let mut ending = self.end_processes(service, store, session, process, stopped);
            if let EndWriter::Mail(mail_stop) = &writer {
                ending.mail_stop = Some(*mail_stop);
            }
            ending
        });
        #[cfg(test)]
        if ending.record_drain {
            super::tests_hook::passes("before replay at orderly stop", &session.id);
        }
        let (result, attempt) = store_attempt(|| {
            if !self.hear_out(service, store, session, process) {
                return Err(internal());
            }
            #[cfg(test)]
            if ending.record_drain {
                super::tests_hook::passes("before the atomic orderly end", &session.id);
            }
            self.write_end(
                service,
                store,
                session,
                process.clone(),
                &mut ending,
                writer,
            )
        });
        if result.is_err() {
            if ending.refused(attempt.held) {
                service.trace("terminal.end_refused");
            }
            *process.ending.lock().expect("PTY end poisoned") = Some(ending);
        }
        result
    }

    /// Ends what the generation runs. This happens once, however often its end has to be written.
    fn end_processes(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        process: &Running,
        stopped: StoppedGeneration,
    ) -> Ending {
        let StoppedGeneration {
            mut end,
            reason,
            record_drain,
            continue_gate,
        } = stopped;
        // The right goes with the tab. The processes stay the role's until the server too has ended.
        service
            .control_roles
            .revoke(service, &session.id, process.generation);
        let final_seq = {
            let mut streams = session.lock_streams();
            self.pump(service, session, &mut streams);
            session.ring.head()
        };
        let opencode_current = || {
            store
                .lock()
                .expect("store poisoned")
                .claude_generation(&session.id, process.generation)
                .is_ok_and(|state| state.is_some_and(|state| state.profile.current()))
        };
        // Check before taking the monitor lock. Its writers run under the store lock.
        if opencode_current() {
            let mut monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
            let last_look = monitor
                .as_mut()
                .and_then(crate::agents::opencode::monitor::Monitor::reconcile_at_exit);
            drop(monitor);
            if let Some(look) = last_look {
                look.wait();
            }
        }
        let server_unit = end_server(process, &mut end);
        service.control_roles.end(
            service,
            &session.id,
            process.generation,
            end.stop.unit.proves_empty(),
        );
        Ending {
            end,
            server_unit,
            reason,
            final_seq,
            at: now(),
            record_drain,
            continue_gate,
            mail_stop: None,
            limited: None,
            captured: None,
            again: Instant::now(),
            pause: None,
        }
    }

    fn write_end(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        session: &Session,
        process: Arc<Running>,
        ending: &mut Ending,
        mut writer: EndWriter<'_>,
    ) -> Result<Option<JsonObject>> {
        let (reason, final_seq) = (ending.reason, ending.final_seq);
        let mut store = store.lock().expect("store poisoned");
        let mut row = terminal(&store, &session.id)?;
        let mut generation = store
            .generation(&row.id, process.generation)
            .map_err(crate::store::dispatch_journal::at!())?
            .ok_or_else(internal)?;
        if generation.ended_at.is_some() {
            return Ok(None);
        }
        let at = ending.at;
        if let (Some(taken), _) = process.first_message_delivery() {
            process
                .settle_dispatch(service, &mut store, &session.id, taken, at)
                .map_err(store_failure)?;
        }
        let record_drain = ending.record_drain
            && store
                .role_id(&row.id)
                .map_err(crate::store::dispatch_journal::at!())?
                .is_some();
        let mut drain_at_limit = false;
        let continue_gate = ending.continue_gate;
        let mut stopped_adapter = None;
        let mut session_end = None;
        // recovery.md: the generation's own verified limit decides reset
        // recovery; the adapter's end below clears it.
        let mut limited = ending.limited;
        if let Some(mut adapter) = store
            .claude_generation(&row.id, process.generation)
            .map_err(crate::store::dispatch_journal::at!())?
        {
            if matches!(reason, EndReason::Closed | EndReason::Exited) {
                session_end = session_end_proof(
                    adapter.binding.client,
                    &ending.end.stop.unit,
                    ending.server_unit.as_ref(),
                );
            }
            drain_at_limit = crate::store::held_limit(&adapter).is_some();
            let previous_stop =
                crate::wire::accounts::parse_limit_timestamp(&adapter.binding.state_since);
            let before_drain = adapter.clone();
            if let Some(input_at) = process.writer.last_write() {
                adapter.input(input_at);
            }
            let usage = match process
                .opencode
                .lock()
                .expect("OpenCode monitor poisoned")
                .as_ref()
            {
                Some(monitor) if adapter.profile.current() => {
                    monitor.record(&mut store, &row.id, process.generation, &mut adapter)
                }
                _ => store.finalize_claude_usage(&row.id, &mut adapter, at),
            };
            if let Err(cause) = usage {
                service.trace("adapter.usage.drain_failed");
                // The end is written with its usage once the other program lets the store go.
                if cause.busy() {
                    return Err(store_failure(cause));
                }
                if !adapter
                    .binding
                    .notes
                    .contains(&AdapterNote::UsageUnreadable)
                {
                    adapter.binding.notes.push(AdapterNote::UsageUnreadable);
                }
            }
            if !adapter.profile.current() {
                adapter = before_drain;
                store
                    .finalize_claude_usage(&row.id, &mut adapter, at)
                    .map_err(crate::store::dispatch_journal::at!())?;
            }
            if ending.captured.is_none() {
                ending.captured = Some(handovers::capture(service, &store, &row, &adapter)?);
            }
            process
                .told
                .lock()
                .expect("PTY signals poisoned")
                .tell(&mut adapter);
            if adapter.profile.current() {
                drain_at_limit |= crate::store::held_limit(&adapter).is_some();
                adapter.read_turn_end_through(at);
                if record_drain || ending.limited.is_none() {
                    limited = store
                        .limit_at_end(&row.id, &adapter)
                        .map_err(crate::store::dispatch_journal::at!())?;
                    ending.limited = limited;
                }
                if adapter.binding.client == AccountClient::Codex {
                    drain_at_limit = limited.is_some()
                        || (drain_at_limit
                            && previous_stop.is_none_or(|since| {
                                adapter.ended_well_at().is_none_or(|done| done <= since)
                            }));
                }
            }
            confirm_notices(&mut store, &row.id, &adapter)?;
            if let Some(reason) = store
                .spending_stop_reason(&row.id, process.generation)
                .map_err(store_failure)?
            {
                adapter.binding.last_error = Some(reason);
            }
            if matches!(ending.mail_stop, Some(MailStop::SilentCodex))
                && super::unread::verified_resume_source(&adapter).is_some()
            {
                adapter.end_silent_codex_mail(at);
            } else {
                adapter.end(at);
            }
            let mail_stop = ending.mail_stop.is_some();
            if mail_stop {
                adapter.mail_resume_refusal =
                    Some(crate::wire::terminals::MailResumeRefusal::Start);
            }
            if !(record_drain || continue_gate || mail_stop) {
                store
                    .save_claude(&row.id, &adapter)
                    .map_err(crate::store::dispatch_journal::at!())?;
            }
            // The drained batch moves the project's share (accounts.md 4.4).
            if adapter.profile.current()
                && let Some(binding) = store
                    .claude_account(&row.id, process.generation)
                    .map_err(crate::store::dispatch_journal::at!())?
            {
                self.usage_committed(&binding.account_id);
            }
            if record_drain || continue_gate || mail_stop {
                stopped_adapter = Some(adapter);
            }
        }
        let since = store
            .task_max_event()
            .map_err(crate::store::dispatch_journal::at!())?;
        apply_end(&mut generation, &ending.end, reason, final_seq, at);
        let after = crate::supervisor::duty::after_exit(
            &store,
            &generation,
            &std::collections::HashMap::new(),
            limited.is_some(),
        )
        .map_err(crate::store::dispatch_journal::at!())?;
        row.state = if reason == EndReason::CoreStop {
            State::Lost
        } else {
            State::Exited
        };
        row.updated_at = at;
        let mut changes = Vec::new();
        if let Some(adapter) = &stopped_adapter {
            // The adapter end travels with the drain, gate continuation or mailbox stop.
            changes.push(Change::PutAdapterState(&row.id, adapter));
        }
        if record_drain {
            // Save the drain and the end together. If either write fails, the next
            // core reconciles the generation that is still recorded as running.
            changes.push(Change::RecoveryDrain {
                terminal: &row.id,
                generation: process.generation,
                at,
                at_limit: drain_at_limit,
            });
        }
        changes.extend([
            Change::EndGeneration(&generation, after, session_end),
            Change::PutTerminal(&row),
        ]);
        if continue_gate {
            changes.push(Change::RecordGateContinuation(&row.id, generation.n));
        }
        if let Some(Some(handover)) = &ending.captured {
            changes.push(Change::PutHandover(handover));
        }
        if let Some(resets_at) = limited {
            changes.push(Change::RecoveryLimit {
                terminal: &row.id,
                generation: process.generation,
                resets_at,
                at,
            });
        }
        let run = crate::project_run::finish(&store, &generation, None, || {
            session.ring.diagnostic_tail()
        })?;
        crate::project_run::changes(&run, &mut changes);
        let result = if let EndWriter::Other(Some((receipt, progress))) = writer {
            let view =
                self.view_with_generation(service, &store, row.clone(), &generation, session_end)?;
            let agent = view.agent.as_ref().ok_or_else(internal)?;
            let mut role = store
                .role(&agent.role_id)
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(internal)?;
            role.session = Some(agent.session.clone());
            if let Some(control) = &mut role.control {
                control.launch = super::launch_state::exited(&generation);
            }
            if let Some(handover) = &mut role.handover {
                handover.input_held = false;
                handover.running = crate::wire::agents::AdapterHandoverRunning::None;
            }
            let outcome = if generation.forced == Some(true) {
                StopOutcome::Forced
            } else {
                StopOutcome::Graceful
            };
            let result = object(StopResult {
                role,
                terminal: view,
                outcome,
            });
            settle(
                &mut store,
                receipt,
                progress,
                &Completion::Succeeded(result.clone()),
                &changes,
            )?;
            Some(result)
        } else {
            store
                .apply(&changes)
                .inspect_err(|_| {
                    if record_drain {
                        service.trace("recovery.drain_commit_failed");
                    }
                })
                .map_err(crate::store::dispatch_journal::at!())?;
            None
        };
        // A retry has no live gate to continue the stop. A window close that
        // began during the stop also leaves that decision to duty or startup.
        if continue_gate {
            match &mut writer {
                EndWriter::Other(_) | EndWriter::Mail(_) => {
                    service.defer_gate_move(&row.id, generation.n);
                }
                EndWriter::Gate(moving) if service.window_close_pending() => {
                    service.defer_gate_move(&row.id, generation.n);
                    drop(moving.take());
                    self.publish_limit_answer_change(service, &store, &row.id);
                }
                EndWriter::Gate(_) => {}
            }
        }
        crate::tasks::publish(service, &store, since);
        crate::tasks::mail::flush(service, &store);
        for task in service.warnings.ended(&row.id, process.generation) {
            crate::tasks::ended::show(service, &store, &task);
        }
        service.attachments.ended(service, &row.id, generation.n);
        self.remember(session, &generation, process);
        if generation.survivors == Survivors::None {
            store.clean_claude_directory(
                &service.platform.paths.dirs().state,
                &row.id,
                generation.n,
            );
        }
        let view = self.load_view(service, &store, row.clone())?;
        service.hub.publish(
            SubscriptionData::TerminalUpdated {
                terminal: view.clone(),
            },
            view.project_id.clone(),
        );
        crate::tasks::status::terminal_changed(service, &store, &row);
        publish_exit(service, &view, final_seq);
        self.wait_changed.notify_waiters();
        service.recovery.terminal_closed(row.project_id.as_deref());
        if view.agent.is_some() {
            service.recovery.ended();
        }
        if let Some(agent) = &view.agent {
            publish_role(service, &store, view.project_id.as_deref(), &agent.role_id);
        }
        publish_project(service, &store, view.project_id.as_deref());
        if let EndWriter::Other(Some((receipt, _))) = writer {
            publish_receipt(service, &store, receipt)?;
        }
        Ok(result)
    }

    fn view_with_generation(
        &self,
        service: &Service,
        store: &Store,
        row: TerminalRecord,
        generation: &GenerationRecord,
        session_end: Option<SessionEndProof>,
    ) -> Result<crate::wire::terminals::Terminal> {
        let mut generations = store
            .generations(Some(&row.id))
            .map_err(crate::store::dispatch_journal::at!())?;
        let current = generations.last_mut().ok_or_else(internal)?;
        *current = generation.clone();
        self.view_with_session_end(service, store, row, &generations, session_end)
            .map_err(crate::store::dispatch_journal::at!())
    }

    pub(crate) fn stop_all(&self, service: &Service) -> bool {
        service.trace("terminals.stop");
        let Some(store) = service.store_handle() else {
            return false;
        };
        let stopped = AtomicBool::new(true);
        std::thread::scope(|scope| {
            for session in self.all() {
                let store = &store;
                let stopped = &stopped;
                scope.spawn(move || {
                    // A watcher can hold the lifecycle fence while waiting for the store.
                    // Start native close on the current generation before waiting for it.
                    let closing = session.running().and_then(|process| {
                        if process.ending.lock().expect("PTY end poisoned").is_some() {
                            return None;
                        }
                        let end = stop_generation(&process, self.grace);
                        Some((process, end))
                    });
                    let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
                    if let Some(process) = session.running() {
                        let generation = process.generation;
                        let mut closing = closing;
                        let mut stopped_generation = || {
                            let end = match closing.take() {
                                Some((closed, end)) if Arc::ptr_eq(&closed, &process) => end,
                                // An operation already in flight may have published a successor.
                                _ => stop_generation(&process, self.grace),
                            };
                            StoppedGeneration {
                                end,
                                reason: EndReason::CoreStop,
                                record_drain: !service.window_close_pending(),
                                continue_gate: false,
                            }
                        };
                        let mut write = || {
                            store_attempt(|| {
                                self.finish_generation(
                                    service,
                                    store,
                                    &session,
                                    &process,
                                    &mut stopped_generation,
                                    EndWriter::Other(None),
                                )
                            })
                        };
                        let (mut result, mut attempt) = write();
                        let deadline = Instant::now() + crate::store::WRITE_RETRY_WINDOW;
                        while result.is_err() && attempt.held {
                            let pause = crate::store::WRITE_RETRY_DELAY;
                            if deadline.saturating_duration_since(Instant::now()) <= pause {
                                break;
                            }
                            std::thread::sleep(pause);
                            if Instant::now() >= deadline {
                                break;
                            }
                            (result, attempt) = write();
                        }
                        if result.is_err() {
                            service.trace("terminal.stop_failed");
                            stopped.store(false, Ordering::Relaxed);
                        }
                        if session.running().is_some()
                            || self
                                .survivors
                                .lock()
                                .expect("PTY survivors poisoned")
                                .contains_key(&(session.id.clone(), generation))
                        {
                            stopped.store(false, Ordering::Relaxed);
                        }
                    }
                    let final_seq = session.ring.head();
                    session.lock_streams().end(
                        &service.hub,
                        StreamEndReason::CoreStopping,
                        final_seq,
                    );
                });
            }
        });
        // A move's thread ends at its next step, with nothing written: the
        // next start settles the move (accounts.md 5.4).
        self.join_moves();
        stopped.load(Ordering::Relaxed)
    }
}

fn refuse_role_tab(store: &Store, terminal: &str, agents: bool, operation: &str) -> Result<()> {
    if store.role_id(terminal).map_err(store_failure)?.is_some() {
        return Err(error(
            if agents {
                ErrorCode::RoleTab
            } else {
                ErrorCode::Conflict
            },
            &format!("Use {operation} for a role tab"),
            false,
            json!({}),
        ));
    }
    Ok(())
}

fn spawning(
    service: &Service,
    row: &TerminalRecord,
    receipt: Option<&Receipt>,
) -> GenerationRecord {
    GenerationRecord {
        terminal_id: row.id.clone(),
        n: row.generation,
        op_id: receipt.map(|receipt| receipt.request.op_id),
        state: GenerationState::Spawning,
        boot: service.platform.processes.boot_id(),
        process: None,
        tree: None,
        unit_kind: *service.unit_kind.lock().expect("containment kind poisoned"),
        cwd_canonical: row.cwd_canonical.clone(),
        core_instance: receipt.map_or_else(
            || service.status_data().core.instance_id.to_string(),
            |receipt| receipt.request.core_instance.clone(),
        ),
        started_at: now(),
        ended_at: None,
        end_reason: None,
        exit_status: None,
        forced: None,
        final_seq: None,
        survivors: Survivors::None,
    }
}

fn sandbox_error(message: &str) -> Failure {
    error(
        ErrorCode::SpawnFailed,
        message,
        false,
        json!({"platform_code": "sandbox_launch_failed"}),
    )
}

fn sandbox_io(err: std::io::Error) -> Failure {
    // Only our own diagnostics are safe to pass through. Library errors
    // (notably JSON/TOML parse errors) may contain private settings.
    if let Some(message) = err
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<worktree_sandbox::SetupError>())
    {
        return sandbox_error(message.0);
    }
    sandbox_error("Check the sandbox paths, client settings and session bus")
}

impl Manager {
    // An immediate hook can precede publication of session.running. Let the
    // launch finish so adapter_report sees the native-process poll and waits
    // for its result outside the lifecycle lock.
    pub(crate) fn wait_for_sandbox_launch(&self, terminal: &str) {
        if let Some(session) = self.get(terminal)
            && session.running().is_none()
        {
            drop(session.lifecycle.lock().expect("PTY lifecycle poisoned"));
        }
    }
}

fn real_sandbox(service: &Service, mode: SandboxMode) -> bool {
    mode == SandboxMode::Worktree && !service.platform.sandbox.simulated()
}

fn sandbox_checkout<'a>(
    service: &Service,
    project: &'a crate::store::ProjectRecord,
    tree: &'a crate::store::WorktreeRecord,
) -> Result<worktree_sandbox::Checkout<'a>> {
    let invalid = || {
        error(
            ErrorCode::SpawnFailed,
            "The sandbox needs a ready linked worktree on its registered branch",
            false,
            json!({"platform_code": "sandbox_linked_worktree_required"}),
        )
    };
    let checkout = worktree_sandbox::Checkout {
        project: project.canonical_path.as_path(),
        path: tree.canonical_path.as_ref().ok_or_else(invalid)?.as_path(),
        common: project.common_dir.as_path(),
        admin: tree.admin_dir.as_ref().ok_or_else(invalid)?.as_path(),
        branch: tree.branch.as_deref().ok_or_else(invalid)?,
    };
    for (path, id) in [
        (checkout.project, &project.file_id),
        (checkout.common, &project.common_dir_file_id),
        (checkout.path, tree.file_id.as_ref().ok_or_else(invalid)?),
    ] {
        if service.platform.paths.file_id(path).ok().as_ref() != Some(id) {
            return Err(invalid());
        }
    }
    Ok(checkout)
}

fn sandbox_state(service: &Service, terminal: &str, generation: u64) -> PathBuf {
    service
        .platform
        .paths
        .dirs()
        .state
        .join("worktree-sandbox")
        .join(terminal)
        .join(generation.to_string())
}

fn prepare_folder_trust(
    service: &Service,
    plan: &mut LaunchPlan,
    spec: &mut LaunchSpec,
    directory: &Path,
    project: &Path,
) -> Result<()> {
    if crate::agents::folder_trust::prepare(
        service.platform.paths.as_ref(),
        plan,
        spec,
        directory,
        project,
    )
    .is_err()
    {
        if plan
            .generation
            .binding
            .notes
            .contains(&AdapterNote::ManagedDialogue)
        {
            return Err(error(
                ErrorCode::PermissionDenied,
                "Claude Code workspace trust could not be prepared",
                false,
                json!({"reason": "managed_dialogue_folder_trust"}),
            ));
        }
        service.trace("adapter.folder_trust_unavailable");
    }
    Ok(())
}

fn default_sandbox_home(
    paths: &dyn ade_platform::Paths,
    client: crate::wire::agents::AccountClient,
) -> Result<PathBuf> {
    paths
        .home()
        .join(client.plain_home())
        .canonicalize()
        .map_err(|_| sandbox_error("The default client home is unavailable"))
}

fn prepare_sandbox(
    service: &Service,
    store: &SharedStore,
    row: &TerminalRecord,
    plan: &LaunchPlan,
    spec: &mut LaunchSpec,
) -> Result<worktree_sandbox::Prepared> {
    let target = SandboxTarget::read(&store.lock().expect("store poisoned"), row, plan)?;
    sandbox_bindings(
        service,
        row,
        plan,
        spec,
        &target,
        |bindings, checkout, spec| {
            let platform = &service.platform;
            platform
                .paths
                .ensure_private_dir(bindings.generation)
                .map_err(spawn_failure)?;
            bindings
                .prepare(platform, &service.git, checkout, spec)
                .map_err(sandbox_io)
        },
    )
}

fn check_restart_sandbox(
    service: &Service,
    store: &Store,
    mode: SandboxMode,
    row: &TerminalRecord,
    plan: &LaunchPlan,
) -> Result<()> {
    if !real_sandbox(service, mode) {
        return Ok(());
    }
    let target = SandboxTarget::read(store, row, plan)?;
    let mut spec = plan.spec.clone();
    spec.cwd = row.cwd_canonical.as_path().into();
    crate::ipc::control::callers::cli_environment(
        &service.platform.paths.dirs().data,
        &mut spec.env,
    );
    sandbox_bindings(
        service,
        row,
        plan,
        &mut spec,
        &target,
        |bindings, checkout, spec| {
            bindings
                .check(&service.platform, checkout, spec)
                .map_err(sandbox_io)
        },
    )
}

struct SandboxTarget {
    project: ProjectRecord,
    tree: WorktreeRecord,
    account: Option<AccountRecord>,
}

impl SandboxTarget {
    fn read(db: &Store, row: &TerminalRecord, plan: &LaunchPlan) -> Result<Self> {
        let tree = db
            .worktree(row.worktree_id.as_deref().ok_or_else(internal)?)
            .map_err(crate::store::dispatch_journal::at!())?
            .ok_or_else(internal)?;
        let project = db
            .project(&tree.project_id)
            .map_err(crate::store::dispatch_journal::at!())?
            .ok_or_else(internal)?;
        let account = plan.recorded["account_id"]
            .as_str()
            .map(|id| {
                db.account(id)
                    .map_err(crate::store::dispatch_journal::at!())?
                    .ok_or_else(|| sandbox_error("The selected account is missing"))
            })
            .transpose()?;
        Ok(Self {
            project,
            tree,
            account,
        })
    }
}

fn sandbox_bindings<T>(
    service: &Service,
    row: &TerminalRecord,
    plan: &LaunchPlan,
    spec: &mut LaunchSpec,
    SandboxTarget {
        project,
        tree,
        account,
    }: &SandboxTarget,
    use_bindings: impl FnOnce(
        worktree_sandbox::Bindings<'_>,
        &worktree_sandbox::Checkout<'_>,
        &mut LaunchSpec,
    ) -> Result<T>,
) -> Result<T> {
    let platform = &service.platform;
    let paths = platform.paths.as_ref();
    let client = plan.generation.binding.client;
    if tree.state != worktrees::State::Ready
        || tree.location == worktrees::Location::Main
        || row.project_id.as_deref() != Some(project.id.as_str())
    {
        return Err(sandbox_error("The selected linked worktree changed"));
    }
    let checkout = sandbox_checkout(service, project, tree)?;
    let plain_codex = client == crate::wire::agents::AccountClient::Codex
        && account
            .as_ref()
            .is_none_or(|record| crate::accounts::plain_home(&record.account));
    let mut storage = match account {
        Some(record) if record.account.client == client => record
            .sandbox_storage(paths, &spec.env, service.shared_history(record).as_deref())
            .map_err(|_| sandbox_error("The selected client home or shared storage changed"))?,
        Some(_) => {
            return Err(sandbox_error(
                "The selected account belongs to another client",
            ));
        }
        None => vec![default_sandbox_home(paths, client)?],
    };
    if plain_codex {
        let linked = codex_storage::linked_grants(platform, &storage[0], spec)?;
        storage.extend(linked.directories);
        if let Some(setting) = linked.sqlite_override {
            spec.args.splice(0..0, ["-c".into(), setting.into()]);
        }
    }
    let ade_platform::EndpointAddress::UnixSocket(socket) =
        platform.ipc.address().map_err(spawn_failure)?
    else {
        return Err(sandbox_error("The ADE socket is unavailable"));
    };
    let directory = generation_directory(service, row);
    let mut executables = vec![ade_platform::own_exe().map_err(sandbox_io)?.to_owned()];
    if let Some(cli) = spec.env.get(OsStr::new("ADE_CLI")) {
        executables.push(PathBuf::from(cli));
    }
    if client == crate::wire::agents::AccountClient::Codex {
        let hook = crate::homes::codex_hooks::forwarder(&paths.dirs().data);
        if hook.is_file() {
            executables.push(hook);
        }
    }
    use_bindings(
        worktree_sandbox::Bindings {
            client,
            owner: paths.home(),
            storage: &storage,
            generation: &directory,
            state: &sandbox_state(service, &row.id, row.generation),
            socket: &socket,
            executables: &executables,
        },
        &checkout,
        spec,
    )
}

pub(crate) fn finish_sandbox(service: &Service, terminal: &str, generation: u64) {
    let paths = service.platform.paths.as_ref();
    let state = sandbox_state(service, terminal, generation);
    let language = Language::chosen(service);
    let message = match worktree_sandbox::recover(
        paths,
        &crate::agents::folder_trust::CLAUDE_WRITE,
        paths.home(),
        &state,
        language,
    ) {
        Ok(None) => return,
        Ok(Some(message)) => message,
        Err(_) => {
            service.trace("sandbox.claude_reconciliation_failed");
            let text = match language {
                Language::English => {
                    "Could not merge Claude Code settings. adehq kept the private copy."
                }
                Language::Russian => {
                    "Не удалось объединить настройки Claude Code. adehq сохранил отдельную копию."
                }
            };
            text.into()
        }
    };
    service.notifications.settings_unmerged(message);
}

fn generation_directory(service: &Service, row: &TerminalRecord) -> PathBuf {
    service
        .platform
        .paths
        .dirs()
        .state
        .join("agents")
        .join(&row.id)
        .join(row.generation.to_string())
}

fn publish_role(service: &Service, store: &Store, project: Option<&str>, role_id: &str) {
    if let Ok(Some(mut role)) = store.role(role_id) {
        service.pty.live_role_view(store, &mut role);
        service.hub.publish(
            SubscriptionData::RoleUpdated { role },
            project.map(str::to_owned),
        );
    }
}

fn watch(service: Arc<Service>, store: SharedStore, session: Arc<Session>, process: Arc<Running>) {
    tokio::spawn(async move {
        let mut exit = None;
        let mut next_record = Instant::now() + RECORD_INTERVAL;
        let mut published_title = None;
        let mut next_title = Instant::now();
        let mut next_adapter = Instant::now();
        let mut limit_tries = Arc::<Mutex<moves::LimitTries>>::default();
        loop {
            tokio::select! {
                _ = session.ring.wake.notified() => {}
                _ = tokio::time::sleep(MONITOR_INTERVAL) => {}
            }
            // The resize, survivor and close calls below use a blocking thread.
            let service = service.clone();
            let store = store.clone();
            let session = session.clone();
            let process = process.clone();
            let result = tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if process.ending.lock().expect("PTY end poisoned").is_some() {
                    super::tests_hook::passes("before monitor retries end", &session.id);
                }
                let _ = moves::answer_waiting_ownership(&service, &store, &session, &process);
                let Some(_fence) = session.lifecycle.try_lock().ok() else {
                    return Some((
                        exit,
                        next_record,
                        published_title,
                        next_title,
                        next_adapter,
                        limit_tries,
                    ));
                };
                if session
                    .running()
                    .is_none_or(|current| current.generation != process.generation)
                    || service
                        .pty
                        .stopping
                        .load(std::sync::atomic::Ordering::Acquire)
                {
                    return None;
                }
                let owed = process
                    .ending
                    .lock()
                    .expect("PTY end poisoned")
                    .as_ref()
                    .map(|ending| ending.again);
                if let Some(again) = owed {
                    if Instant::now() >= again
                        && finish(&service, &store, &session, process, exit.as_ref(), _fence)
                    {
                        return None;
                    }
                    return Some((
                        exit,
                        next_record,
                        published_title,
                        next_title,
                        next_adapter,
                        limit_tries,
                    ));
                }
                // Its reports come before decisions that depend on the observed state.
                let heard = service
                    .pty
                    .write_owed_reports(&service, &store, &session, &process, false);
                if heard
                    && service
                        .pty
                        .try_return_stop(&service, &store, &session, &process)
                {
                    return None;
                }
                let time = Instant::now();
                let (title, hook_review) = {
                    let mut streams = session.lock_streams();
                    service.pty.pump(&service, &session, &mut streams);
                    let screen = &streams.screen;
                    (
                        screen.title().map(str::to_owned),
                        screen.codex_hook_review(),
                    )
                };
                crate::agents::opencode::monitor::titled(&process.opencode, title.as_deref());
                if title != published_title && time >= next_title {
                    let store = store.lock().expect("store poisoned");
                    if let Ok(row) = terminal(&store, &session.id) {
                        let _ = service.pty.publish_updated(&service, &store, row);
                    }
                    published_title = title;
                    next_title = time + Duration::from_millis(250);
                }
                if let Ok(_resize) = process.resize.try_lock() {
                    apply_settlements(&service, &store, &session, &process);
                }
                if time >= next_record {
                    refresh_record(&store, &session, &process);
                    next_record = time + RECORD_INTERVAL;
                }
                let adapter_tick = time >= next_adapter;
                let mut left_by_person = false;
                let mut stopped_for_spending = false;
                if adapter_tick {
                    super::hand_session::tick(&service, &store, &session, &process);
                    let permission = super::managed::tick(&service, &store, &session, &process);
                    if permission == Some(crate::agents::managed::Permission::Asked)
                        && let Some(agent) = &process.agent
                    {
                        agent.permission_asked(&service);
                    }
                    let mut refused = false;
                    match update_adapter(
                        &service,
                        &store,
                        &session,
                        &process,
                        permission,
                        hook_review,
                    ) {
                        // New usage moves the project's share (accounts.md 4.4).
                        Ok((account, left, stopped)) => {
                            left_by_person = left;
                            stopped_for_spending = stopped;
                            if let Some(account) = account {
                                service.pty.usage_committed(&account);
                            }
                        }
                        Err(_) => {
                            refused = true;
                            service.trace("adapter.update_failed");
                        }
                    }
                    if process
                        .look_at_processes(&service, &store, &session.id)
                        .is_err()
                    {
                        refused = true;
                        service.trace("adapter.update_failed");
                    }
                    read_calls(&service, &session.id, &process);
                    next_adapter = if refused {
                        Instant::now() + REFUSED_PAUSE
                    } else {
                        time + Duration::from_millis(250)
                    };
                }
                let poll_exit = true;
                #[cfg(test)]
                let poll_exit = poll_exit
                    && !session
                        .exit_monitor_paused
                        .load(std::sync::atomic::Ordering::Relaxed);
                if poll_exit
                    && exit.is_none()
                    && let Ok(Some(status)) = process.tree.try_wait()
                {
                    exit = Some((time + EXIT_DRAIN, status));
                }
                if exit.is_none()
                    && !session.ring.is_closed()
                    && let Some(agent) = &process.agent
                {
                    agent.observe(&service, session.ring.head(), time);
                }
                let local_failed = process
                    .opencode
                    .lock()
                    .expect("OpenCode monitor poisoned")
                    .as_ref()
                    .is_some_and(crate::agents::opencode::monitor::Monitor::failed_locally);
                let over = stopped_for_spending
                    || local_failed
                    || process.writer.unsettled()
                    || exit
                        .as_ref()
                        .is_some_and(|(deadline, _)| time >= *deadline || session.ring.is_closed());
                if over {
                    // Shutdown owns the orderly end once it has started native close.
                    if service.pty.check_stopping().is_err() {
                        return None;
                    }
                    if finish(&service, &store, &session, process, exit.as_ref(), _fence) {
                        return None;
                    }
                    return Some((
                        exit,
                        next_record,
                        published_title,
                        next_title,
                        next_adapter,
                        limit_tries,
                    ));
                }
                drop(_fence);
                if heard && adapter_tick && exit.is_none() && !left_by_person {
                    service.pty.observe_automatic_move(
                        &service,
                        &store,
                        &session,
                        &process,
                        &limit_tries,
                    );
                }
                Some((
                    exit,
                    next_record,
                    published_title,
                    next_title,
                    next_adapter,
                    limit_tries,
                ))
            })
            .await;
            let Ok(Some(next)) = result else { break };
            (
                exit,
                next_record,
                published_title,
                next_title,
                next_adapter,
                limit_tries,
            ) = next;
        }
    });
}

/// Writes the end of the watched generation. False while the store refuses it: the watch goes on and
/// writes it later, or the tab would count as running until the core's next start.
fn finish(
    service: &Service,
    store: &Mutex<Store>,
    session: &Session,
    process: Arc<Running>,
    exit: Option<&(Instant, ExitStatus)>,
    fence: MutexGuard<'_, ()>,
) -> bool {
    let status = exit.map(|(_, status)| status.clone());
    let sign_in_account = process.sign_in_account.clone();
    let end = (EndReason::Exited, status.clone(), service.pty.grace);
    let finalized = service
        .pty
        .finalize(service, store, session, process, end, None)
        .is_ok();
    drop(fence);
    if !finalized {
        service.trace("terminal.finalize_failed");
    } else if let Some(id) = sign_in_account {
        service.sign_in_tab_exited(&id, status.as_ref());
    }
    finalized
}

/// What the running program itself has said and the store has not taken yet. The program says each
/// of it once.
#[derive(Default)]
pub(super) struct Told {
    overloads: Vec<crate::agents::overload::Overload>,
    limit: Option<(crate::agents::claude::LimitRefusal, i64)>,
    permission: Option<crate::agents::managed::Permission>,
}

impl Told {
    pub(super) fn pending(&self) -> bool {
        !self.overloads.is_empty() || self.limit.is_some() || self.permission.is_some()
    }

    fn tell(&self, adapter: &mut crate::claude::Generation) {
        for overload in &self.overloads {
            adapter.overloaded(overload.clone());
        }
        if let Some((refusal, at)) = &self.limit {
            adapter.refused_at_limit(refusal.clone(), *at);
        }
    }
}

/// Refresh the generation's adapter state. Returns the account to check the
/// gates of when the generation's usage grew, and whether the agent stands at a limit at which a
/// person had stopped it: the plan leaves it there.
fn update_adapter(
    service: &Arc<Service>,
    store: &Mutex<Store>,
    session: &Session,
    process: &Running,
    permission: Option<crate::agents::managed::Permission>,
    hook_review: Option<bool>,
) -> Result<(Option<String>, bool, bool)> {
    let (overloads, limit, answered) =
        (process.managed.lock().expect("managed transport poisoned"))
            .as_mut()
            .map(|runtime| {
                (
                    runtime.take_overloads(),
                    runtime.take_limit(),
                    runtime.heard(),
                )
            })
            .unwrap_or_default();
    #[cfg(test)]
    {
        let pause = session.before_adapter_store.lock().unwrap().take();
        if let Some(pause) = pause {
            pause();
        }
    }
    let mut store = store.lock().expect("store poisoned");
    let mut told = process.told.lock().expect("PTY signals poisoned");
    told.overloads.extend(overloads);
    told.limit = limit.map(|refusal| (refusal, now())).or(told.limit.take());
    told.permission = permission.or(told.permission);
    let permission = told.permission;
    let Some(mut adapter) = store
        .claude_generation(&session.id, process.generation)
        .map_err(store_failure)?
    else {
        return Ok((None, false, false));
    };
    let before = adapter.clone();
    adapter.observe_spawn(now());
    // Codex says on the terminal that its question is open, so this needs no folder.
    crate::agents::codex_binding::follow_hook_review(&mut adapter, hook_review, now());
    // The approval and the rollout are read in the account's folder.
    let (turn_started, key_turn) = if adapter.profile.current() {
        clear_codex_trust(service, &mut adapter);
        let turns = crate::agents::codex_binding::follow_rollout(&mut adapter, now());
        adapter.find_refusal(now());
        turns
    } else {
        (None, None)
    };
    if let Some(at) = process.writer.last_write() {
        adapter.input(at);
    }
    if let Some(permission) = permission {
        adapter.permission(permission, now());
    }
    if adapter.profile.current()
        && let Some(monitor) = process
            .opencode
            .lock()
            .expect("OpenCode monitor poisoned")
            .as_ref()
    {
        monitor
            .record(&mut store, &session.id, process.generation, &mut adapter)
            .map_err(store_failure)?;
    } else {
        store
            .sync_claude_usage(&session.id, &mut adapter, false)
            .map_err(store_failure)?;
    }
    if !adapter.profile.current() {
        // Drop state derived by a reader whose registration changed during the read.
        adapter = before.clone();
        // The open question and a request come from the running process, not from the home.
        crate::agents::codex_binding::follow_hook_review(&mut adapter, hook_review, now());
        if let Some(permission) = permission {
            adapter.permission(permission, now());
        }
        store
            .sync_claude_usage(&session.id, &mut adapter, false)
            .map_err(store_failure)?;
    }
    if let Some(reason) = store
        .spending_stop_reason(&session.id, process.generation)
        .map_err(store_failure)?
    {
        adapter.binding.last_error = Some(reason);
        if store.save_claude(&session.id, &adapter).is_err() {
            service.trace("adapter.update_failed");
        }
        // Finalization drains any complete records already on their way.
        // Do not deliver new work or take the automatic move path.
        return Ok((None, false, true));
    }
    // These come from the running process too.
    told.tell(&mut adapter);
    let ownership_waiting = process.ownership_waits();
    if ownership_waiting
        && !matches!(
            process
                .ownership_dialog
                .lock()
                .expect("ownership dialog poisoned")
                .delivery,
            super::claude_ownership::Delivery::None
        )
    {
        adapter.mark_ownership_delivery_unconfirmed();
    }
    // It is put to work now, whatever pays for it.
    adapter.brought_back &= !process.person_wrote();
    adapter.binding.usage = store
        .generation_usage(&session.id, Some(process.generation))
        .map_err(store_failure)?;
    let key_check = match key_turn.filter(|_| adapter.profile.current()) {
        Some(turn) => super::key_sign_in::codex::observe(&store, &session.id, &mut adapter, turn)
            .map_err(store_failure)?,
        None => None,
    };
    {
        let mut managed = process.managed.lock().expect("managed transport poisoned");
        let runtime = managed.as_mut();
        if let Some(model) = runtime
            .as_deref()
            .and_then(|runtime| runtime.observed_model())
        {
            adapter.observed_model = Some(model.to_owned());
        }
        if adapter != before {
            store
                .save_claude(&session.id, &adapter)
                .map_err(store_failure)?;
        }
        if let Some(runtime) = runtime {
            runtime.model_recorded();
        }
    }
    *told = Told::default();
    drop(told);
    if adapter.key_sign_in_refusal != before.key_sign_in_refusal {
        super::key_sign_in::changed(service, &store, process, &adapter);
    }
    if let Some(check) = key_check {
        service.pty.codex_key_checks.schedule(service, check);
    }
    let reread = (adapter.compaction_reread, adapter.compaction_observed_at);
    let reread_changed = reread != (before.compaction_reread, before.compaction_observed_at);
    if reread_changed {
        service.trace("compaction.reread.missed");
    }
    let (delivery, accepted) = process.first_message_delivery();
    let used_tokens = adapter.binding.usage.as_ref().is_some_and(|usage| {
        usage.input_tokens > 0
            || usage.cache_read_tokens > 0
            || usage.cache_write_tokens > 0
            || usage.output_tokens > 0
    });
    // The evidence comes before the bound: a report read at its end still counts.
    let verified = adapter.profile.current()
        && adapter.binding.session.verification == AdapterVerification::Verified
        && !ownership_waiting
        && !adapter.ownership_delivery_unconfirmed();
    if let Some(taken) = delivery {
        process
            .settle_dispatch(
                service,
                &mut store,
                &session.id,
                taken,
                accepted.unwrap_or_else(now),
            )
            .map_err(store_failure)?;
    } else if verified && let Some(at) = turn_started {
        process
            .settle_dispatch(service, &mut store, &session.id, true, at)
            .map_err(store_failure)?;
    }
    let launch_changed = process
        .launch
        .lock()
        .expect("PTY launch poisoned")
        .as_mut()
        .is_some_and(|launch| {
            let mut confirmed =
                accepted.is_some_and(|at| launch.message_taken(process.generation, at));
            if verified {
                confirmed = confirmed
                    || turn_started.is_some_and(|at| {
                        launch.confirm_from(process.generation, "turn_start", at)
                    })
                    || (used_tokens && launch.confirm_from(process.generation, "usage", now()));
            }
            launch.expire(Instant::now()) || confirmed
        });
    // One request can follow another with the state unchanged.
    let asks_anew = process
        .opencode
        .lock()
        .expect("OpenCode monitor poisoned")
        .as_ref()
        .is_some_and(crate::agents::opencode::monitor::Monitor::asks_anew);
    if process
        .adapter_dirty
        .swap(false, std::sync::atomic::Ordering::AcqRel)
        || asks_anew
        || adapter.binding != before.binding
        || adapter.observed_model != before.observed_model
        || adapter.session_model != before.session_model
        || reread_changed
        || launch_changed
    {
        let row = terminal(&store, &session.id)?;
        publish_role(
            service,
            &store,
            row.project_id.as_deref(),
            &adapter.binding.role_id,
        );
        service.pty.publish_updated(service, &store, row)?;
    }
    if confirm_notices(&mut store, &session.id, &adapter)? {
        crate::tasks::mail::flush(service, &store);
    }
    observe_task_turn(service, &mut store, session, process, &adapter, now())?;
    super::mail_wake::tick(service, &store, session, process, &adapter, now());
    let (known, grown) = {
        let mut dialogue = process.dialogue.lock().expect("PTY dialogue poisoned");
        (dialogue.known(), dialogue.grown(&adapter, now()))
    };
    // The first look at a file finds only what was in it before.
    let written = (known && grown.is_some_and(|size| size > 0)).then(now);
    let worked = process
        .opencode
        .lock()
        .expect("OpenCode monitor poisoned")
        .as_ref()
        .and_then(crate::agents::opencode::monitor::Monitor::worked);
    if let Some(at) = written.max(answered).max(worked) {
        service.warnings.alive(&session.id, process.generation, at);
    }
    if let Some(size) = grown.filter(|size| *size == 0 || adapter.profile.current()) {
        let row = terminal(&store, &session.id)?;
        service.hub.publish(
            SubscriptionData::TerminalDialogueUpdated(DialogueUpdated {
                terminal_id: session.id.clone(),
                generation: process.generation,
                size,
            }),
            row.project_id,
        );
    }
    // A message that a person has sent since puts the agent back under the plan.
    let left = adapter.carried().is_some_and(|one| one.by_person) && !process.written_to();
    // A limit told in the dialogue reaches the account that nobody can ask.
    let refused = match adapter.binding.limit != before.binding.limit && adapter.profile.current() {
        true => service
            .record_claude_refusal(
                &mut store,
                &session.id,
                process.generation,
                adapter.stands_until(now()),
            )
            .map_err(store_failure)?,
        false => None,
    };
    if adapter.binding.usage == before.binding.usage || !adapter.profile.current() {
        return Ok((refused, left, false));
    }
    let account = store
        .claude_account(&session.id, process.generation)
        .map_err(store_failure)?
        .map(|binding| binding.account_id);
    Ok((account, left, false))
}

/// Counts the calls that the session's own record has got (tasks.md 2.4). Only this tick reads
/// them, and without the store.
fn read_calls(service: &Service, terminal: &str, process: &Running) {
    let watch = || process.dialogue.lock().expect("PTY dialogue poisoned");
    let Some(place) = watch().unread() else {
        return;
    };
    match crate::dialogue::calls::read(&place) {
        Ok((steps, next, more)) => {
            service
                .warnings
                .recorded((terminal, process.generation), steps);
            watch().read(&place, next, more);
        }
        // The next record brings another try.
        Err(_) => watch().read(&place, place.from, false),
    }
}

/// The agent has read what an idle wait brought it, once a later turn has ended by itself.
fn confirm_notices(
    store: &mut Store,
    terminal: &str,
    adapter: &crate::claude::Generation,
) -> Result<bool> {
    match adapter.read_through() {
        Some(read) => store
            .confirm_notices(terminal, adapter.generation, read)
            .map_err(store_failure),
        None => Ok(false),
    }
}

fn observe_task_turn(
    service: &Service,
    store: &mut Store,
    session: &Session,
    process: &Running,
    adapter: &crate::claude::Generation,
    at: i64,
) -> Result<()> {
    let last_input = process.writer.last_write();
    let last_report = process.last_task_report.load(Ordering::Acquire);
    let (confirmed_idle, turn_report) = process.reported_idle(adapter);
    crate::tasks::ended::observe(
        service,
        store,
        &session.id,
        adapter,
        &crate::tasks::ended::Activity {
            latest: last_input
                .max(session.ring.last_output())
                .max(Some(last_report)),
            confirmed_idle,
            turn_report,
            waiting: false,
        },
        at,
    )?;
    Ok(())
}

#[cfg(test)]
impl Manager {
    pub(crate) fn test_observe_task_turn(&self, service: &Service, id: &str, at: i64) -> i64 {
        let session = self.get(id).unwrap();
        let _fence = session.lifecycle.lock().unwrap();
        let process = session.running().unwrap();
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let adapter = store
            .claude_generation(id, process.generation)
            .unwrap()
            .unwrap();
        observe_task_turn(service, &mut store, &session, &process, &adapter, at).unwrap();
        process.last_task_report.load(Ordering::Acquire)
    }
}

fn apply_settlements(
    service: &Service,
    store: &Mutex<Store>,
    session: &Session,
    process: &Running,
) {
    for result in session.ring.take_settled() {
        if matches!(result, Settled::Resize { .. }) {
            process
                .resize_unsettled
                .store(false, std::sync::atomic::Ordering::Release);
        }
        match result {
            Settled::Resize {
                size,
                applied: true,
            } => {
                let size = Size {
                    cols: size.cols(),
                    rows: size.rows(),
                };
                // A later synchronous resize can already have superseded this one.
                if process.control.size().cols() == size.cols
                    && process.control.size().rows() == size.rows
                {
                    let _ =
                        service
                            .pty
                            .apply_size(service, store, session, process.generation, size);
                }
            }
            Settled::Input { written, len } => {
                let tag = json!({"terminal": process.tag, "written": written, "len": len});
                service
                    .platform
                    .trace
                    .emit(&tag.to_string(), None, Stage::Core("input.settled"));
            }
            Settled::Resize { applied: false, .. } => {}
        }
    }
}

/// The person can approve ADE's launch hooks at any time after the start, and Codex reports nothing
/// until the first message, so the note is checked against Codex's config while it stands.
fn clear_codex_trust(service: &Service, adapter: &mut crate::claude::Generation) {
    use crate::wire::agents::AdapterNote;
    let notes = &adapter.binding.notes;
    if adapter.codex_scoped_hooks
        && notes.contains(&AdapterNote::HooksPending)
        && !notes.contains(&AdapterNote::LaunchShape)
        && service.codex_home_approved(&adapter.profile, &adapter.home, || true)
    {
        adapter
            .binding
            .notes
            .retain(|note| *note != AdapterNote::HooksPending);
    }
}

fn refresh_record(store: &Mutex<Store>, session: &Session, process: &Running) {
    let Ok(tree) = process.tree.record() else {
        return;
    };
    let _ =
        store
            .lock()
            .expect("store poisoned")
            .record_tree(&session.id, process.generation, tree);
}

struct End {
    stop: StopReport,
    tree: Option<ade_platform::RecordedTree>,
}

enum EndWriter<'a> {
    Gate(&'a mut Option<gates::GateMove>),
    Other(Option<(&'a Receipt, &'a OperationProgress)>),
    Mail(MailStop),
}

#[derive(Clone, Copy)]
enum MailStop {
    Ordinary,
    /// The writer closed a silent Codex resume with the person's mark still at zero.
    SilentCodex,
}

struct StoppedGeneration {
    end: End,
    reason: EndReason,
    record_drain: bool,
    continue_gate: bool,
}

/// The end of a generation until the store has it. The processes are gone by then, so a refused
/// write is repeated from here: the reason and the time stay those of the end itself.
pub(super) struct Ending {
    end: End,
    server_unit: Option<UnitState>,
    reason: EndReason,
    final_seq: u64,
    at: i64,
    record_drain: bool,
    continue_gate: bool,
    mail_stop: Option<MailStop>,
    /// Saved before a non-shutdown end clears the adapter's live limit.
    limited: Option<Option<i64>>,
    /// Read once: this takes the outgoing agent's note out of its folder.
    captured: Option<Option<crate::store::HandoverRecord>>,
    again: Instant,
    /// The last pause, unless a held store was the reason for it.
    pause: Option<Duration>,
}

impl Ending {
    /// Sets the next try. True for the first one in a row that the store refused although nobody
    /// holds it.
    fn refused(&mut self, held: bool) -> bool {
        let last = self.pause.take();
        if !held {
            let longer = last.map_or(REFUSED_PAUSE, |last| (last * 2).min(LONGEST_END_PAUSE));
            self.pause = Some(longer);
        }
        self.again = Instant::now() + self.pause.unwrap_or(REFUSED_PAUSE);
        !held && last.is_none()
    }
}

fn stop_generation(process: &Running, grace: Duration) -> End {
    // Capture live members before close can empty the unit.
    let tree = process.tree.record().ok();
    process.writer.stop();
    let stop = process.control.close(grace).unwrap_or_else(|_| StopReport {
        root: process
            .tree
            .try_wait()
            .ok()
            .flatten()
            .unwrap_or(ExitStatus::Unknown),
        forced: true,
        unit: UnitState::Unknown {
            reason: "close failed",
        },
    });
    process.control.detach_output();
    End { stop, tree }
}

/// End the private server of the generation, if it has one, and wait for it: it writes the session,
/// so the generation leaves no survivors only when its tab and this server are both proved gone.
/// The tab has ended and the server has answered the last look at its session.
fn end_server(process: &Running, end: &mut End) -> Option<UnitState> {
    let mut server = process.server.lock().expect("OpenCode server poisoned");
    let lease = server.as_mut()?;
    if let Some(monitor) = process
        .opencode
        .lock()
        .expect("OpenCode monitor poisoned")
        .as_mut()
    {
        monitor.detach();
    }
    let Some(left) = lease.end() else {
        *server = None;
        return Some(UnitState::Empty);
    };
    // One tree is recorded for the next core, and an empty tab says nothing about the server.
    if end.stop.unit.proves_empty() {
        end.stop.unit = UnitState::Unknown {
            reason: "the private server is not proved gone",
        };
        end.tree = Some(left.record);
    }
    left.unit
}

fn session_end_proof(
    client: crate::wire::agents::AccountClient,
    tab: &UnitState,
    server: Option<&UnitState>,
) -> Option<SessionEndProof> {
    if *tab != UnitState::SessionEmpty {
        return None;
    }
    let proof = SessionEndProof::for_client(client);
    match (proof, server) {
        (SessionEndProof::Tab, _) => Some(proof),
        (
            SessionEndProof::TabAndPrivateServer,
            Some(UnitState::Empty | UnitState::SessionEmpty),
        ) => Some(proof),
        _ => None,
    }
}

#[cfg(test)]
mod session_end_tests {
    use super::*;

    pub(super) fn fixture(root: &Path) -> Service {
        let (platform, _) =
            ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(root)).unwrap();
        let projects = platform.paths.canonicalize(root).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let db =
            rusqlite::Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,
               common_dir_file_id,state,added_at,updated_at)
             VALUES ('p','fixture','Fixture',?1,?1,'1:1',?1,'1:2','ok',0,0)",
            [projects.as_str()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO worktrees (id,project_id,path,canonical_path,location,origin,
               state,created_at,updated_at)
             VALUES ('w','p',?1,?1,'sibling','ade','ready',0,0)",
            [projects.as_str()],
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
               VALUES ('r','p','worker','Worker','codex','never_started',0,0);
             INSERT INTO terminals (id,project_id,worktree_id,role_id,cwd,cwd_canonical,
               shell_program,shell_args,env_names,cols,rows,state,generation,position,created_at,updated_at)
               SELECT 't','p','w','r',path,canonical_path,'sh','[]','[]',80,24,'exited',1,0,0,0
               FROM worktrees WHERE id = 'w';
             INSERT INTO generations (terminal_id,n,state,boot,unit_kind,cwd_canonical,
               core_instance,started_at,survivors,launch)
               SELECT 't',1,'running','fixture-boot','session',cwd_canonical,'fixture',0,'possible',
                 json_object('client','codex','session_id','conversation')
               FROM terminals WHERE id = 't';",
        )
        .unwrap();
        let service = Service::new(
            platform,
            guard,
            projects,
            crate::ipc::default_limits(),
            Manager::new(4096, 10, Duration::from_secs(1)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
        service
    }

    #[test]
    fn session_end_proof_requires_every_expected_writer_to_be_gone() {
        use crate::wire::agents::AccountClient::{Codex, OpenCode2};

        let empty = UnitState::SessionEmpty;
        assert_eq!(
            session_end_proof(Codex, &empty, None),
            Some(SessionEndProof::Tab)
        );
        assert_eq!(session_end_proof(OpenCode2, &empty, None), None);
        for stopped_server in [UnitState::SessionEmpty, UnitState::Empty] {
            assert_eq!(
                session_end_proof(OpenCode2, &empty, Some(&stopped_server)),
                Some(SessionEndProof::TabAndPrivateServer)
            );
        }
        for held in [
            UnitState::Live { members: 1 },
            UnitState::Found {
                members: vec![ade_platform::ProcessIdentity {
                    pid: 42,
                    started: "1".into(),
                    boot: "fixture-boot".into(),
                }],
            },
            UnitState::NoneFound,
            UnitState::Unknown { reason: "deadline" },
        ] {
            assert_eq!(session_end_proof(Codex, &held, None), None);
            assert_eq!(session_end_proof(OpenCode2, &held, Some(&empty)), None);
            assert_eq!(session_end_proof(OpenCode2, &empty, Some(&held)), None);
        }
    }
}

fn unit_kind(containment: &Containment) -> UnitKind {
    match containment {
        Containment::Cgroup { .. } => UnitKind::Cgroup,
        Containment::Job => UnitKind::Job,
        Containment::Session { .. } => UnitKind::Session,
    }
}

fn apply_end(
    generation: &mut GenerationRecord,
    end: &End,
    reason: EndReason,
    final_seq: u64,
    at: i64,
) {
    generation.state = GenerationState::Ended;
    generation.ended_at = Some(at);
    generation.end_reason = Some(reason);
    generation.exit_status = Some(end.stop.root.clone());
    generation.forced = Some(end.stop.forced);
    generation.final_seq = Some(final_seq);
    generation.tree = end.tree.clone().or_else(|| generation.tree.take());
    generation.survivors = if end.stop.unit.proves_empty() {
        Survivors::None
    } else {
        Survivors::Possible
    };
}

fn publish_exit(service: &Service, terminal: &crate::wire::terminals::Terminal, final_seq: u64) {
    if let Some(exit) = terminal.exit.clone() {
        // Every end of a generation passes here once (logging.md 3).
        service.pty.look_for_ended_limits();
        tracing::info!(
            terminal = %terminal.id,
            generation = terminal.generation,
            exit_status = %crate::log::wire(&exit.status),
            reason = %crate::log::wire(&exit.reason),
            forced = exit.forced,
            "terminal exited"
        );
        service.hub.publish(
            SubscriptionData::TerminalExited {
                terminal_id: terminal.id.clone(),
                generation: terminal.generation,
                exit,
                final_seq,
            },
            terminal.project_id.clone(),
        );
    }
}

fn publish_project(service: &Service, store: &Store, project: Option<&str>) {
    if let Some(id) = project
        && let Ok(Some(row)) = store.project(id)
        && row.removed_at.is_none()
        && let Ok(project) = project_view(service, store, row)
    {
        service
            .hub
            .publish(SubscriptionData::ProjectUpdated { project }, None);
    }
}

fn scoped_receipt(receipt: &Receipt, row: &TerminalRecord, task: Option<String>) -> Receipt {
    let mut request = receipt.request.clone();
    request.target = Some(OperationTarget {
        kind: "terminal".into(),
        id: row.id.clone(),
    });
    request.scope = OperationScope {
        requester: request.scope.requester.clone(),
        project_id: row.project_id.clone(),
        task,
        terminal_id: Some(row.id.clone()),
        generation: Some(row.generation),
    };
    Receipt { request }
}

fn progress(phase: &str) -> OperationProgress {
    OperationProgress {
        phase: Some(phase.into()),
        plan: None,
        trees: Vec::new(),
        unit_kind: None,
        survivors: Survivors::None,
    }
}

fn settle(
    store: &mut Store,
    receipt: &Receipt,
    progress: &OperationProgress,
    result: &Completion,
    changes: &[Change<'_>],
) -> Result<()> {
    store
        .update_operation(
            receipt.request.op_id,
            progress,
            Some(result),
            now(),
            changes,
        )
        .map_err(crate::store::dispatch_journal::at!())
}

fn publish_receipt(service: &Service, store: &Store, receipt: &Receipt) -> Result<()> {
    if let OperationLookup::Found(record) = store
        .operation(receipt.request.op_id, now())
        .map_err(crate::store::dispatch_journal::at!())?
        && let Some(operation) = operation_view(*record)
    {
        service
            .hub
            .publish(SubscriptionData::OperationUpdated { operation }, None);
    }
    Ok(())
}

fn check_respawn(row: &TerminalRecord, generation: u64) -> Result<()> {
    expect_generation(row.generation, Some(generation))?;
    ensure_open(row)?;
    if matches!(row.state, State::Running | State::Starting) {
        return Err(error(
            ErrorCode::TerminalRunning,
            "The terminal is still running",
            false,
            json!({}),
        ));
    }
    Ok(())
}

fn resolve_location(service: &Service, store: &Store, cwd: &Cwd) -> Result<Location> {
    let paths = service.platform.paths.as_ref();
    let specific = match cwd {
        Cwd::Worktree { worktree_id } => Some(
            store
                .worktree(worktree_id)
                .map_err(crate::store::dispatch_journal::at!())?
                .ok_or_else(|| not_found("worktree", worktree_id))?,
        ),
        _ => None,
    };
    let path = match cwd {
        Cwd::Worktree { .. } => {
            let tree = specific.as_ref().expect("worktree already selected");
            tree.canonical_path
                .as_ref()
                .map(|path| path.as_path().to_owned())
                .ok_or_else(|| cwd_invalid(&tree.path))?
        }
        Cwd::Project { project_id } => store
            .project(project_id)
            .map_err(crate::store::dispatch_journal::at!())?
            .filter(|project| project.removed_at.is_none())
            .ok_or_else(|| not_found("project", project_id))?
            .canonical_path
            .as_path()
            .to_owned(),
        Cwd::Path { path } => PathBuf::from(path),
    };
    let canonical = paths.canonicalize(&path).map_err(|cause| match cause {
        PlatformError::UnsupportedPath { reason } => error(
            ErrorCode::PathUnsupported,
            "Unsupported terminal directory",
            false,
            json!({"reason": reason.wire_reason()}),
        ),
        PlatformError::PathTooLong { len, max } => error(
            ErrorCode::PathTooLong,
            "Terminal directory path is too long",
            false,
            json!({"len": len, "max": max}),
        ),
        _ => cwd_invalid(&path.to_string_lossy()),
    })?;
    if !canonical.as_path().is_dir() {
        return Err(cwd_invalid(canonical.as_str()));
    }
    let mut location = Location {
        cwd: canonical,
        checkout_root: false,
        project: None,
        worktree: None,
        task: None,
        common_dir: None,
    };
    let mut specificity = 0;
    for project in store
        .projects(false)
        .map_err(crate::store::dispatch_journal::at!())?
    {
        if specific
            .as_ref()
            .is_some_and(|tree| tree.project_id != project.id)
            || matches!(cwd, Cwd::Project { project_id } if *project_id != project.id)
        {
            continue;
        }
        if location.project.is_none() && paths.is_within(&project.canonical_path, &location.cwd) {
            location.checkout_root = project.canonical_path == location.cwd;
            location.project = Some(project.id.clone());
            location.common_dir = Some(project.common_dir.clone());
        }
        for tree in store
            .worktrees(&project.id)
            .map_err(crate::store::dispatch_journal::at!())?
        {
            if specific
                .as_ref()
                .is_some_and(|selected| selected.id != tree.id)
            {
                continue;
            }
            let Some(path) = &tree.canonical_path else {
                continue;
            };
            let length = path.as_str().len();
            if length > specificity && paths.is_within(path, &location.cwd) {
                specificity = length;
                location.checkout_root = path == &location.cwd;
                location.project = Some(project.id.clone());
                location.common_dir = Some(project.common_dir.clone());
                location.worktree = Some(tree.id);
                location.task = tree.task;
            }
        }
    }
    if let Some(tree) = &specific
        && location.worktree.as_ref() != Some(&tree.id)
    {
        return Err(cwd_invalid(&tree.path));
    }
    if let Some(id) = &location.worktree
        && store
            .worktree(id)
            .map_err(crate::store::dispatch_journal::at!())?
            .is_none_or(|tree| tree.state != worktrees::State::Ready)
    {
        return Err(error(
            ErrorCode::Conflict,
            "The terminal worktree is not ready",
            false,
            json!({"worktree_id": id}),
        ));
    }
    Ok(location)
}

fn cwd_invalid(path: &str) -> Failure {
    error(
        ErrorCode::CwdInvalid,
        "The terminal directory does not exist",
        false,
        json!({"path": path}),
    )
}

fn validate_env(env: &[EnvEntry]) -> Result<Vec<String>> {
    let mut names = HashSet::new();
    for entry in env {
        if Environment::is_reserved(OsStr::new(&entry.name))
            || entry.value.contains('\0')
            || !names.insert(entry.name.to_ascii_lowercase())
        {
            return Err(invalid("/args/env"));
        }
    }
    Ok(env.iter().map(|entry| entry.name.clone()).collect())
}

fn shell_accounts(accounts: bool, explicit: Option<&Vec<AccountBinding>>) -> Result<Accounts> {
    if accounts {
        return Ok(Accounts::Shell(explicit.cloned()));
    }
    if explicit.is_some() {
        return Err(invalid("/args/accounts"));
    }
    Ok(Accounts::Disabled)
}

fn base_environment(service: &Service) -> Result<Environment> {
    service
        .platform
        .shells
        .base_environment(false)
        .map(|base| base.env)
        .map_err(|_| {
            error(
                ErrorCode::Unavailable,
                "The shell environment is unavailable",
                true,
                json!({"dependency": "shell"}),
            )
        })
}

fn launch_spec(
    service: &Service,
    shell: Option<ShellArgs>,
    sign_in: Option<&AccountBinding>,
) -> Result<(Shell, LaunchSpec)> {
    let shells = service.platform.shells.as_ref();
    let mut env = terminal_environment(service)?;
    let (program, args) = if let Some(binding) = sign_in {
        let (program, args) = service.account_login_command(binding, &mut env)?;
        (program, args.iter().copied().map(Into::into).collect())
    } else if let Some(shell) = shell
        && let Some(program) = shell.program
    {
        let path =
            start::find_name(&service.platform, OsStr::new(&program), &env).map_err(|_| {
                error(
                    ErrorCode::ShellNotFound,
                    "The shell was not found",
                    false,
                    json!({"program": program}),
                )
            })?;
        (
            path,
            shell
                .args
                .unwrap_or_default()
                .into_iter()
                .map(Into::into)
                .collect::<Vec<_>>(),
        )
    } else {
        let default = shells.default_shell().map_err(|_| {
            error(
                ErrorCode::Unavailable,
                "The default shell is unavailable",
                true,
                json!({"dependency": "shell"}),
            )
        })?;
        (default.program, default.args)
    };
    if !Path::new(&program).is_absolute() {
        return Err(error(
            ErrorCode::ShellNotFound,
            "The shell path is invalid",
            false,
            json!({"program": program}),
        ));
    }
    let shell = Shell {
        program: program.to_string_lossy().into_owned(),
        args: args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
    };
    Ok((
        shell,
        LaunchSpec {
            program,
            args,
            cwd: PathBuf::new(),
            env,
            tag: String::new(),
            sandbox: None,
        },
    ))
}

pub(crate) fn terminal_environment(service: &Service) -> Result<Environment> {
    let mut env = base_environment(service)?;
    env.set("TERM", "xterm-256color");
    env.set("COLORTERM", "truecolor");
    env.set("TERM_PROGRAM", "ADE");
    for name in [
        "ADE_TERMINAL_ID",
        "ADE_GENERATION",
        "ADE_PROJECT_ID",
        "ADE_WORKTREE_ID",
        "ADE_ROLE_ID",
        "ADE_CLI",
        "ADE_CONTROL_FILE",
        // Only `account.sign_in` marks a tab; an inherited name must not (accounts.md 1.8).
        SIGN_IN_MARK,
    ] {
        env.remove(OsStr::new(name));
    }
    Ok(env)
}

fn spawn_failure(cause: PlatformError) -> Failure {
    match cause {
        PlatformError::Timeout { after, .. } => error(
            ErrorCode::Timeout,
            "Terminal start timed out",
            true,
            json!({"what": "spawn", "after_ms": after.as_millis()}),
        ),
        cause => error(
            ErrorCode::SpawnFailed,
            "The terminal could not start",
            false,
            json!({"platform_code": cause.code()}),
        ),
    }
}

#[cfg(test)]
#[path = "admission_tests.rs"]
mod admission_tests;

/// The launch-time poll of homes.md 3.3 for a Codex role, off the spawn's thread. A launch shape
/// that leaves N unknown shows `launch_shape` and `hooks_pending` (the `/hooks` fallback); so does
/// a projected home where Codex has no approval of ADE's hooks yet.
fn record_codex(
    service: &Arc<Service>,
    process: &Arc<Running>,
    terminal_id: &str,
    program: PathBuf,
    root: u32,
    root_start: Option<u64>,
    (account_id, scoped_hooks): (Option<String>, bool),
) {
    let processes = service.codex_processes();
    // Observing the host may outlast the generation. Keep the instance lock
    // and PTY handles out of the poll so the core can finish stopping.
    let service = Arc::downgrade(service);
    let terminal_id = terminal_id.to_owned();
    let process = Arc::downgrade(process);
    std::thread::spawn(move || {
        let shape = codex_process::shape(&program);
        let recorded = codex_process::record(processes.as_ref(), root, &shape, &std::thread::sleep);
        let Some(process) = process.upgrade() else {
            return;
        };
        if recorded == Recorded::LaunchShape
            && shape != Shape::Unresolved
            && let Some(start) = root_start
        {
            let _ = process.codex_native.late_launch.set(LateCodexLaunch {
                root: ProcessStamp { pid: root, start },
                shape,
                account_id: account_id.clone(),
                scoped_hooks,
            });
        }
        let recorded = *process.codex_native.poll.get_or_init(|| recorded);
        let Some(service) = service.upgrade() else {
            return;
        };
        if service.pty.check_stopping().is_err() {
            return;
        }
        let Some(store) = service.store_handle() else {
            return;
        };
        let mut notes = Vec::new();
        if recorded == Recorded::LaunchShape {
            notes.extend([AdapterNote::LaunchShape, AdapterNote::HooksPending]);
        }
        if account_id
            .as_deref()
            .is_some_and(|account_id| service.codex_trust_pending(account_id, scoped_hooks))
        {
            notes.push(AdapterNote::HooksPending);
        }
        if notes.is_empty() {
            return;
        }
        let mut store = store.lock().expect("store poisoned");
        if process.codex_native.get() != Some(&recorded) {
            return;
        }
        if let Ok(Some(mut state)) = store.claude_generation(&terminal_id, process.generation) {
            let before = state.binding.notes.clone();
            for note in notes {
                if !state.binding.notes.contains(&note) {
                    state.binding.notes.push(note);
                }
            }
            if state.binding.notes != before && store.save_claude(&terminal_id, &state).is_ok() {
                process
                    .adapter_dirty
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
    });
}

#[cfg(test)]
mod sandbox_tests {
    use super::*;
    use crate::{
        agents::claude::{LaunchAccount, LaunchRequest},
        wire::accounts::{AccountClient, AccountKind},
    };
    use ade_platform::{Sandbox, SandboxCapability, SandboxProfile, fake};
    use std::fs;

    // Exercise real preflight decisions without launching a client, a proxy or a bus.
    struct NoProxy;

    impl Sandbox for NoProxy {
        fn capability(&self) -> SandboxCapability {
            SandboxCapability::None { reason: "fixture" }
        }

        fn wrap(
            &self,
            _: &LaunchSpec,
            _: &SandboxProfile,
        ) -> std::result::Result<LaunchSpec, PlatformError> {
            panic!("preflight must not wrap a client")
        }
    }

    fn fixture(root: &Path) -> (Service, fake::FakeHandle) {
        let (mut platform, machine) = fake::platform(fake::FakeConfig::new(root)).unwrap();
        platform.sandbox = Arc::new(NoProxy);
        fs::create_dir_all(platform.paths.home()).unwrap();
        let projects = platform.paths.canonicalize(root).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let service = Service::new(
            platform,
            guard,
            projects,
            crate::ipc::default_limits(),
            Manager::new(4096, 10, Duration::from_secs(1)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
        (service, machine)
    }

    #[test]
    fn old_antigravity_keeps_interactive_trust_and_version_note() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (service, _) = fixture(&root);
        let directory = root.join("generation");
        let account = LaunchAccount {
            account_id: Uuid::now_v7().to_string(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: root.join("agy"),
            home: None,
            client_version: Some("1.5.27".into()),
        };
        let mut plan = LaunchPlan::build_antigravity(
            LaunchRequest {
                terminal_id: &Uuid::now_v7().to_string(),
                role_id: &Uuid::now_v7().to_string(),
                generation: 1,
                cwd: &root,
                owner_home: service.platform.paths.home(),
                account: &account,
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "fixture",
                forwarder: &root.join("ade-core"),
                generation_dir: &directory,
            },
            Environment::new(),
            0,
        )
        .unwrap();
        let mut spec = plan.spec.clone();
        prepare_folder_trust(&service, &mut plan, &mut spec, &directory, &root).unwrap();
        assert!(plan.settings.is_none());
        assert_eq!(spec.args, plan.spec.args);
        assert!(
            plan.generation
                .binding
                .notes
                .contains(&AdapterNote::UnsupportedVersion)
        );
    }

    #[test]
    fn account_preflight_keeps_auto_file_fallback_only_when_unavailable() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the native Git account preflight fixture is qualified only on Linux",
            );
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (service, machine) = fixture(&root);
        let paths = service.platform.paths.as_ref();
        let client = AccountClient::Codex;
        let home = root.join("client");
        fs::create_dir(&home).unwrap();
        paths
            .link_directory(&home, &paths.home().join(client.plain_home()))
            .unwrap();
        assert_eq!(default_sandbox_home(paths, client).unwrap(), home);
        let store = service.store_handle().unwrap();
        let preflight = || {
            roles::sandbox_account_preflight(
                &service,
                SandboxMode::Worktree,
                &store.lock().unwrap(),
                client,
                None,
            )
        };
        let config = home.join("config.toml");
        fs::write(&config, "cli_auth_credentials_store = 'auto'").unwrap();
        machine.set_faults(|f| f.secrets.unavailable = true);
        assert!(preflight().is_err());
        fs::write(home.join("auth.json"), b"{}").unwrap();
        preflight().unwrap();
        machine.set_faults(|f| f.secrets.unavailable = false);
        machine.lock_secrets(true);
        assert!(preflight().unwrap_err().message.contains("Unlock"));
        machine.lock_secrets(false);
        assert!(preflight().unwrap_err().message.contains("xdg-dbus-proxy"));
        machine.set_faults(|f| f.secrets.unavailable = true);
        fs::write(&config, "cli_auth_credentials_store = 'keyring'").unwrap();
        assert!(preflight().is_err());
        fs::write(&config, "cli_auth_credentials_store = 'file'").unwrap();
        preflight().unwrap();
    }

    #[test]
    fn recovery_waits_for_empty_even_without_a_saved_tree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (service, _) = fixture(&root);
        let paths = service.platform.paths.as_ref();
        let terminal = Uuid::now_v7().to_string();
        let host = paths.home().join(".claude.json");
        let generation = |n, survivors| GenerationRecord {
            terminal_id: terminal.clone(),
            n,
            op_id: None,
            state: GenerationState::Ended,
            boot: service.platform.processes.boot_id(),
            process: None,
            tree: None,
            unit_kind: UnitKind::Session,
            cwd_canonical: paths.canonicalize(&root).unwrap(),
            core_instance: Uuid::now_v7().to_string(),
            started_at: 0,
            ended_at: Some(1),
            end_reason: Some(EndReason::CoreCrash),
            exit_status: None,
            forced: None,
            final_seq: None,
            survivors,
        };
        let project = root.to_str().unwrap();
        for n in [1, 2] {
            let state = sandbox_state(&service, &terminal, n);
            fs::create_dir_all(state.join("home")).unwrap();
            let entries = [root.clone(), root.join("checkout")];
            fs::write(
                state.join("projects.json"),
                serde_json::to_vec(&entries).unwrap(),
            )
            .unwrap();
            fs::write(state.join("base"), b"{}").unwrap();
            let data = json!({"projects":{(project):{(format!("key{n}")): true}}});
            fs::write(state.join("home/.claude.json"), data.to_string()).unwrap();
        }
        let roles = &service.control_roles;
        roles.recover_sandboxes(
            &service,
            &[
                generation(1, Survivors::None),
                generation(2, Survivors::Possible),
            ],
        );
        let merged =
            || serde_json::from_slice::<serde_json::Value>(&fs::read(&host).unwrap()).unwrap();
        assert_eq!(merged()["projects"][project], json!({"key1":true}));
        roles.end(&service, &terminal, 2, false);
        assert_eq!(merged()["projects"][project], json!({"key1":true}));
        roles.end(&service, &terminal, 2, true);
        assert_eq!(
            merged()["projects"][project],
            json!({"key1":true,"key2":true})
        );
        assert!(!sandbox_state(&service, &terminal, 2).exists());
    }
}
