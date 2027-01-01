//! Owns the service lifetime, one store connection, and the recovery/shutdown order.

mod cleanup;
mod continuation;
#[cfg(test)]
pub(crate) mod dispatch_tests;
pub(crate) mod duty;
mod gate_restart;
mod machine;
mod reads;
mod recovery;
pub(crate) mod recovery_reason;
pub(crate) mod settings;
mod views;
mod window_close;

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fmt,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use ade_platform::{
    CanonicalPath, EnvSource, InstanceGuard, InstancePhase, IpcConnection, IpcListener, Platform,
    PlatformError, SHUTDOWN_BUDGET, ShutdownReady, Stage, accept_error_passes,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::{
    events::Hub,
    git::{self, GitContext, GitRunner, RepositoryQueue},
    ipc::{self, Authentication, Decoder, Local, connection},
    pty::{Manager, lifecycle::REFUSED_PAUSE},
    store::{Store, StoreError, UnitKind, daily, store_attempt},
    wire::{
        agents::RolePermission,
        common::{CoreInfo, CoreState, EnvInfo, EnvironmentSource, GitInfo, StoreInfo, StoreState},
        events::{CoreData, SubscriptionData},
        projects::Project,
        session::Limits,
    },
};

pub(crate) use recovery::{check_trees, interrupted, survivor_evidence};
pub(crate) use views::{project as project_view, snapshot, terminal as terminal_view};

const REQUEST_DRAIN: Duration = Duration::from_secs(1);
const STORE_CLOSE_RECHECK_BOUND: Duration = Duration::from_secs(1);
const STORE_CLOSE_RECHECK_INTERVAL: Duration = Duration::from_millis(5);
/// How long shutdown waits for a stopped installer to finish its cleanup.
const INSTALL_STOP_BOUND: Duration = Duration::from_secs(5);
/// From the stop signal to the end of the last client in an account's folder (accounts.md 1.5).
/// Claude Code gives a renewal of its sign-in up after 30 s, so none is saved later. The service
/// manager ends the core 45 s after the signal (platform.md 3.2).
const ACCOUNT_CLIENT_STOP_BOUND: Duration = SHUTDOWN_BUDGET;
const DAILY_BACKUP_BUDGET: Duration = Duration::from_secs(20);
/// How long a start waits for a store that another connection holds (core-ipc 6.2): the bound of a
/// whole ordered stop with the default grace (1.5), so that it waits out any core still closing.
/// The longest of 60 stops of a core in daily use took 3.2 s.
pub(crate) const HELD_STORE_BOUND: Duration = Duration::from_secs(12);
const HELD_STORE_PAUSE: Duration = Duration::from_millis(100);
/// The pause between tries once the core has said that its store is held.
const HELD_STORE_LATER_PAUSE: Duration = Duration::from_secs(5);
/// The pause after an accept the system could not finish, as for the LAN listener.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct Options {
    #[cfg(feature = "test-loopback")]
    pub loopback: Option<LoopbackOptions>,
}

#[cfg(feature = "test-loopback")]
pub struct LoopbackOptions {
    pub test_root: PathBuf,
    pub port_file: PathBuf,
    pub origin: String,
}

#[derive(Debug)]
pub struct StartError {
    status: u8,
    body: Value,
}

impl StartError {
    fn new(status: u8, body: Value) -> Self {
        Self { status, body }
    }

    pub fn exit_status(&self) -> u8 {
        self.status
    }

    pub fn platform(error: PlatformError) -> Self {
        match error {
            PlatformError::AlreadyRunning { pid, endpoint } => Self::new(
                3,
                json!({"error": "already_running", "pid": pid, "endpoint": endpoint.raw()}),
            ),
            PlatformError::RuntimeDirUnavailable { .. } | PlatformError::PathTooLong { .. } => {
                Self::new(
                    4,
                    json!({"error": "runtime_dir_unavailable", "detail": error.to_string()}),
                )
            }
            PlatformError::Unsupported { .. } => Self::new(
                1,
                json!({"error": "unsupported", "detail": error.to_string()}),
            ),
            _ => Self::internal(),
        }
    }

    fn internal() -> Self {
        Self::new(1, json!({"error": "internal", "incident": Uuid::now_v7()}))
    }

    fn endpoint(error: impl fmt::Display) -> Self {
        Self::new(
            4,
            json!({"error": "endpoint_unavailable", "detail": error.to_string()}),
        )
    }

    fn stop_timeout() -> Self {
        Self::new(1, json!({"error": "stop_timeout"}))
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.body.fmt(formatter)
    }
}

impl std::error::Error for StartError {}

pub(crate) struct Service {
    pub(crate) platform: Arc<Platform>,
    pub(crate) decoder: Decoder,
    pub(crate) hub: Hub,
    pub(crate) limits: Limits,
    // The slot controls the connection's lifetime. Modules share the inner
    // mutex and acquire it only for their store transactions.
    pub(crate) store: RwLock<Option<Arc<Mutex<Store>>>>,
    reads: reads::Reads,
    // Dispatchers share read permits. The supervisor drains them after setting Stopping.
    pub(crate) active_requests: Arc<tokio::sync::RwLock<()>>,
    settings_change: Mutex<()>,
    window_close_pending: Mutex<Option<crate::events::ConnectionId>>,
    window_close_step: Arc<tokio::sync::Mutex<()>>,
    /// The agents of the last window whose accounts are asked once the core is ready.
    restore_asks: Mutex<Option<window_close::AskedRestore>>,
    /// Until every agent of `restore_asks` is settled and in the summary.
    restore_pending: AtomicBool,
    gate_restarts: gate_restart::Holds,
    pub(crate) sandbox_operations: Mutex<()>,
    /// One creation of a new project runs at a time (projects.md 2.2), and a cancel waits for it.
    pub(crate) creation_lock: Mutex<()>,
    pub(crate) machine_load: Mutex<crate::wire::telemetry::MachineLoad>,
    pub(crate) hosts: crate::hosts::Registry,
    pub(crate) ci: crate::ci::Cache,
    pub(crate) ci_receipts: crate::tasks::ci_receipts::Reader,
    pub(crate) task_status: crate::tasks::status::Coalescer,
    /// The last status published per task, for the status-only comparison.
    pub(crate) task_status_last:
        Mutex<std::collections::HashMap<String, crate::wire::tasks::TaskStatus>>,
    /// Set once the service is in its `Arc`, so a deferred status event can
    /// schedule its own one-shot release timer.
    pub(crate) self_weak: std::sync::OnceLock<std::sync::Weak<Service>>,
    pub(crate) runtime_handle: std::sync::OnceLock<tokio::runtime::Handle>,
    pub(crate) mail: crate::tasks::mail::Mail,
    pub(crate) attachments: crate::ipc::dispatch::attachments::Uploads,
    pub(crate) owner_pages_previews: crate::ipc::dispatch::owner_pages::import::Previews,
    pub(crate) git: GitRunner,
    pub(crate) project_branches: crate::git::project_branches::Catalogue,
    pub(crate) repositories: RepositoryQueue,
    pub(crate) pty: Manager,
    pub(crate) lan: crate::lan::Lan,
    pub(crate) remote: crate::remote::Remote,
    pub(crate) notifications: crate::notifications::Notifications,
    pub(crate) accounts: crate::accounts::Registry,
    pub(crate) meetings: crate::meetings::Meetings,
    pub(crate) handover_build: Duration,
    pub(crate) worker_ended_quiet_ms: i64,
    pub(crate) warnings: crate::tasks::warnings::Registry,
    pub(crate) usage: crate::usage::Usage,
    pub(crate) local_models: crate::local_models::Registry,
    pub(crate) handover_confirm_default: crate::handover::ConfirmDefault,
    /// The owner's own client icons, read once at start (core-ipc 14).
    pub(crate) client_icons: Vec<crate::wire::accounts::ClientIcon>,
    pub(crate) adapter_reports: crate::agents::ReportDiagnostics,
    #[cfg(feature = "test-loopback")]
    pub(crate) hook_test_instance: std::sync::OnceLock<(PathBuf, String)>,
    #[cfg(any(test, feature = "test-loopback"))]
    pub(crate) claude_test_registry: std::sync::OnceLock<url::Url>,
    #[cfg(any(test, feature = "test-loopback"))]
    codex_processes: std::sync::OnceLock<Arc<dyn crate::homes::codex_process::Procs + Send + Sync>>,
    /// Replaces `ACCEPT_PAUSE`, for the test that a stop is taken during the pause.
    #[cfg(test)]
    accept_pause: std::sync::OnceLock<Duration>,
    pub(crate) approvals: crate::control::approvals::Approvals,
    pub(crate) approval_pending_ms: i64,
    pub(crate) cli_session_ms: i64,
    pub(crate) control_roles: crate::ipc::control::callers::Roles,
    pub(crate) control_availability: crate::wire::control::ControlAvailability,
    pub(crate) unit_kind: Arc<Mutex<UnitKind>>,
    /// The native recovery writer (recovery.md).
    pub(crate) recovery: duty::Duty,
    /// The automatic pass over the folders of finished tasks (core-ipc 4.4.9).
    cleanup: Arc<cleanup::Cleanup>,
    environment_reload: Mutex<()>,
    state: Mutex<CoreData>,
    /// Wakes the opener that waits for a held store when the core stops.
    state_changed: Condvar,
    // A blocking task can outlive the stop deadline. Keep the instance locked
    // until every such task has dropped the service and, as the store shares
    // this guard, until the store's connection has closed.
    guard: Arc<InstanceGuard>,
}

impl Service {
    pub(crate) fn codex_processes(
        &self,
    ) -> Arc<dyn crate::homes::codex_process::Procs + Send + Sync> {
        #[cfg(any(test, feature = "test-loopback"))]
        if let Some(processes) = self.codex_processes.get() {
            return processes.clone();
        }
        Arc::new(crate::homes::codex_process::ProcProcs)
    }

    #[cfg(test)]
    pub(crate) fn test_codex_processes(
        &self,
    ) -> Option<&(dyn crate::homes::codex_process::Procs + Send + Sync)> {
        self.codex_processes.get().map(Arc::as_ref)
    }

    #[cfg(test)]
    pub(crate) fn set_test_codex_processes(
        &self,
        processes: Arc<dyn crate::homes::codex_process::Procs + Send + Sync>,
    ) {
        assert!(self.codex_processes.set(processes).is_ok(), "new service");
    }

    /// The core's Git runner, for the source repository's reads (homes.md 1.6).
    pub(crate) fn git_runner(&self) -> &GitRunner {
        &self.git
    }

    /// Whether the core offers feature `create_project` (projects.md 2): every real core does, as
    /// `project.create` and its companions work (S5a-1b).
    pub(crate) fn offers_create_project(&self) -> bool {
        true
    }

    pub(crate) fn new(
        platform: Platform,
        guard: InstanceGuard,
        projects_root: CanonicalPath,
        limits: Limits,
        pty: Manager,
    ) -> Result<Self, StartError> {
        let platform = Arc::new(platform);
        let unit_kind = Arc::new(Mutex::new(UnitKind::Unknown));
        let git = GitRunner::new(platform.clone(), unit_kind.clone());
        let instance_id = Uuid::now_v7().to_string();
        let state = CoreData {
            core: CoreInfo {
                version: env!("CARGO_PKG_VERSION").into(),
                instance_id: instance_id.clone(),
                installation_id: None,
                build: Some(ade_platform::build_id().into()),
                boot: platform.processes.boot_id().as_str().into(),
                state: CoreState::Starting,
                started_at: timestamp(now()),
            },
            store: StoreInfo {
                state: StoreState::Opening,
                schema_version: None,
                path: platform
                    .paths
                    .dirs()
                    .state
                    .join("ade.sqlite3")
                    .to_string_lossy()
                    .into_owned(),
                last_backup: None,
                last_backup_missing: false,
            },
            environment: EnvInfo {
                source: EnvironmentSource::Inherited,
                warning: None,
                read_at: timestamp(now()),
            },
            git: GitInfo {
                available: false,
                version: None,
            },
            projects_root: Some(projects_root),
            skip_folder_trust: Some(true),
            new_roles_permission: Some(RolePermission::Default),
        };
        let decoder = Decoder::new().map_err(|_| StartError::internal())?;
        let lan = crate::lan::Lan::open(&platform.paths.dirs().state);
        let remote = crate::remote::Remote::open(&platform.paths.dirs().state);
        let notifications = crate::notifications::Notifications::open(&platform.paths.dirs().state);
        let meetings = crate::meetings::Meetings::new(platform.paths.clone());
        let client_icons = crate::accounts::icons::load(
            &platform
                .paths
                .dirs()
                .data
                .join(crate::accounts::icons::FOLDER),
        );
        let control_availability =
            crate::ipc::control::callers::availability(platform.pty.as_ref());
        use crate::wire::control::ControlUnavailableCause;
        platform.trace.emit(
            "ade-core",
            None,
            ade_platform::Stage::ControlAvailability {
                cause: control_availability.cause.map(|cause| match cause {
                    ControlUnavailableCause::NoContainment => "no_containment",
                    ControlUnavailableCause::Platform => "platform",
                }),
            },
        );
        let local_models = crate::local_models::Registry::new(&platform);
        Ok(Self {
            control_availability,
            approvals: Default::default(),
            approval_pending_ms: crate::control::approvals::DEFAULT_PENDING_MS,
            cli_session_ms: crate::control::sessions::DEFAULT_SESSION_MS,
            control_roles: Default::default(),
            platform,
            decoder,
            hub: Hub::new(instance_id, limits.clone()),
            limits,
            store: RwLock::new(None),
            reads: Default::default(),
            active_requests: Arc::default(),
            settings_change: Mutex::new(()),
            window_close_pending: Default::default(),
            window_close_step: Arc::default(),
            restore_asks: Default::default(),
            restore_pending: AtomicBool::new(false),
            gate_restarts: Default::default(),
            sandbox_operations: Mutex::new(()),
            creation_lock: Mutex::new(()),
            machine_load: Mutex::default(),
            hosts: crate::hosts::Registry::default(),
            ci: crate::ci::Cache::default(),
            ci_receipts: crate::tasks::ci_receipts::Reader::default(),
            task_status: crate::tasks::status::Coalescer::default(),
            attachments: Default::default(),
            owner_pages_previews: Default::default(),
            task_status_last: Mutex::new(std::collections::HashMap::new()),
            self_weak: std::sync::OnceLock::new(),
            runtime_handle: std::sync::OnceLock::new(),
            mail: Default::default(),
            git,
            project_branches: Default::default(),
            repositories: RepositoryQueue::default(),
            pty,
            lan,
            remote,
            notifications,
            meetings,
            accounts: crate::accounts::Registry::default(),
            usage: crate::usage::Usage::load(),
            local_models,
            handover_confirm_default: Default::default(),
            handover_build: Duration::from_secs(30),
            worker_ended_quiet_ms: 300_000,
            warnings: Default::default(),
            client_icons,
            adapter_reports: crate::agents::ReportDiagnostics::default(),
            #[cfg(feature = "test-loopback")]
            hook_test_instance: std::sync::OnceLock::new(),
            #[cfg(test)]
            accept_pause: std::sync::OnceLock::new(),
            #[cfg(any(test, feature = "test-loopback"))]
            claude_test_registry: std::sync::OnceLock::new(),
            #[cfg(any(test, feature = "test-loopback"))]
            codex_processes: std::sync::OnceLock::new(),
            unit_kind,
            recovery: duty::Duty::default(),
            cleanup: Arc::default(),
            environment_reload: Mutex::new(()),
            state: Mutex::new(state),
            state_changed: Condvar::new(),
            guard: Arc::new(guard),
        })
    }

    pub(crate) fn with_git_context<T>(
        &self,
        store: &Mutex<Store>,
        call: impl FnOnce(&GitContext<'_>) -> T,
    ) -> T {
        let state = self.status_data();
        let projects_root = state.projects_root.as_ref().expect("projects root set");
        let publish = |mut data: SubscriptionData| {
            if let SubscriptionData::ProjectAdded { project }
            | SubscriptionData::ProjectUpdated { project } = &mut data
            {
                self.mark_paused(std::slice::from_mut(project));
            }
            self.hub.publish(data, None);
        };
        let recheck = |generations: &[(String, u64)]| self.pty.recheck(self, store, generations);
        let context = GitContext {
            runner: &self.git,
            store,
            queue: &self.repositories,
            projects_root,
            publish: &publish,
            core_instance: &state.core.instance_id,
            recheck_generations: &recheck,
        };
        call(&context)
    }

    pub(crate) fn paused_projects(&self) -> BTreeSet<String> {
        crate::pick::paused_projects(&self.platform.paths.dirs().config)
    }

    /// `Project.paused` for projects that were read without the policy file.
    pub(crate) fn mark_paused(&self, projects: &mut [Project]) {
        let paused = self.paused_projects();
        for project in projects {
            project.paused = paused.contains(&project.id).then_some(true);
        }
    }

    /// Each project whose pause a written policy changed, given the ones paused before it.
    pub(crate) fn publish_pauses(&self, store: &Store, before: &BTreeSet<String>) {
        let after = self.paused_projects();
        for id in before.symmetric_difference(&after) {
            // A removed project has no row to show.
            let _ = crate::project_run::publish(self, store, id);
        }
    }

    pub(crate) fn store_handle(&self) -> Option<Arc<Mutex<Store>>> {
        self.store.read().expect("store slot poisoned").clone()
    }

    pub(crate) fn status_data(&self) -> CoreData {
        self.with_core_state(Clone::clone)
    }

    pub(crate) fn projects_root(&self) -> CanonicalPath {
        self.with_core_state(|state| state.projects_root.clone().expect("projects root set"))
    }

    pub(crate) fn skip_folder_trust(&self) -> bool {
        self.with_core_state(|state| state.skip_folder_trust == Some(true))
    }

    /// The app-wide setting for new roles. It is read once, where a role is created.
    pub(crate) fn new_roles_permission(&self) -> RolePermission {
        self.with_core_state(|state| state.new_roles_permission.unwrap_or_default())
    }

    pub(crate) fn with_core_state<T>(&self, read: impl FnOnce(&CoreData) -> T) -> T {
        read(&self.state.lock().expect("core state poisoned"))
    }

    fn set_state(
        &self,
        phase: CoreState,
        store: Option<StoreInfo>,
        installation_id: Option<Uuid>,
    ) -> bool {
        let mut state = self.state.lock().expect("core state poisoned");
        if state.core.state == CoreState::Stopping {
            return false;
        }
        state.core.state = phase;
        if let Some(store) = store {
            state.store = store;
            state.core.installation_id = installation_id.map(|id| id.to_string());
        }
        self.hub
            .publish(SubscriptionData::CoreUpdated(state.clone()), None);
        self.state_changed.notify_all();
        true
    }

    pub(crate) fn reload_environment(&self, refresh: bool) -> Result<EnvInfo, PlatformError> {
        let _reload = self
            .environment_reload
            .lock()
            .expect("environment reload poisoned");
        let result = self.platform.shells.base_environment(refresh)?;
        let info = EnvInfo {
            source: match result.source {
                EnvSource::LoginShell { .. } => EnvironmentSource::LoginShell,
                EnvSource::UserProfileBlock => EnvironmentSource::UserProfileBlock,
                EnvSource::Inherited => EnvironmentSource::Inherited,
            },
            warning: (!result.warnings.is_empty()).then(|| {
                result
                    .warnings
                    .iter()
                    .map(|warning| match warning {
                        ade_platform::EnvWarning::ProbeTimedOut { .. } => {
                            "The login-shell probe timed out"
                        }
                        ade_platform::EnvWarning::ProbeExited { .. } => {
                            "The login-shell probe exited unsuccessfully"
                        }
                        ade_platform::EnvWarning::ProbeOutputMissing => {
                            "The user's environment could not be read"
                        }
                        ade_platform::EnvWarning::ProbeNoise { .. } => {
                            "The login-shell profile wrote output"
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(". ")
            }),
            read_at: timestamp(now()),
        };
        let git_program = self
            .platform
            .shells
            .resolve_program(OsStr::new("git"), &result.env)
            .ok();
        let git = git::refresh_git(
            &self.git,
            &self.platform.paths.dirs().state,
            git_program,
            result.env,
        )
        .unwrap_or(GitInfo {
            available: false,
            version: None,
        });
        let became_available = {
            let mut state = self.state.lock().expect("core state poisoned");
            let stopping = state.core.state == CoreState::Stopping;
            if stopping && !refresh {
                return Ok(info);
            }
            let became_available = refresh && !stopping && git.available && !state.git.available;
            state.environment = info.clone();
            state.git = git;
            if refresh {
                self.hub
                    .publish(SubscriptionData::CoreUpdated(state.clone()), None);
            }
            became_available
        };
        if became_available {
            self.reconcile_after_environment_reload();
        }
        Ok(info)
    }

    /// ADE-851: a branch switched outside ADE reaches the screens without a `worktree.list`.
    fn follow_main_folders(&self) {
        let stopping = self.pty.check_stopping().is_err();
        let Some(store) = self.store_handle().filter(|_| !stopping) else {
            return;
        };
        if self
            .with_git_context(&store, git::follow_main_folders)
            .is_err()
        {
            self.trace("git.follow_main_folders_failed");
        }
    }

    fn reconcile_after_environment_reload(&self) {
        let Some(store) = self.store_handle() else {
            return;
        };
        let projects = store.lock().expect("store poisoned").projects(false);
        let Ok(projects) = projects else {
            self.trace("git.reload_reconciliation_failed");
            return;
        };
        for project in projects {
            let reconciled = self.with_git_context(&store, |context| {
                let turn = context.queue.enter(&project.common_dir)?;
                git::reconcile_project(context, &turn, &project.id)
            });
            if reconciled.is_err() {
                self.trace("git.reload_reconciliation_failed");
            }
        }
    }

    pub(crate) fn trace(&self, marker: &'static str) {
        self.platform
            .trace
            .emit("ade-core", None, Stage::Core(marker));
    }

    fn prune_expired_records(&self) {
        let slot = self.store.read().expect("store slot poisoned");
        if let Some(store) = slot.as_ref()
            && store.lock().expect("store poisoned").retain(now()).is_err()
        {
            self.trace("store.retention_failed");
        }
        drop(slot);
        self.attachments.reclaim(self, false);
    }

    /// Try a store that another connection holds until it opens or fails in another way, or give
    /// None once the core stops. No try takes the holder's lock away or goes round it. After the
    /// bound the core is degraded and says why, and the tries go on at a slower pace.
    fn wait_for_store(&self) -> Option<Result<Store, StoreError>> {
        self.trace("store.locked");
        let since = Instant::now();
        let mut pause = HELD_STORE_PAUSE;
        loop {
            let (state, _) = self
                .state_changed
                .wait_timeout_while(
                    self.state.lock().expect("core state poisoned"),
                    pause,
                    |state| state.core.state != CoreState::Stopping,
                )
                .expect("core state poisoned");
            if state.core.state == CoreState::Stopping {
                return None;
            }
            let told = state.core.state == CoreState::Degraded;
            drop(state);
            match Store::open(self.platform.paths.as_ref(), &self.guard) {
                Err(StoreError::Open { status, .. }) if status.state == StoreState::Locked => {
                    if !told && since.elapsed() >= HELD_STORE_BOUND {
                        pause = HELD_STORE_LATER_PAUSE;
                        if self.set_state(CoreState::Degraded, Some(*status), None) {
                            self.trace("core.degraded");
                        }
                    }
                }
                opened => {
                    // Recovery follows, and until it ends the core is starting as in any start.
                    if told && opened.is_ok() {
                        let store = StoreInfo {
                            state: StoreState::Opening,
                            ..self.status_data().store
                        };
                        self.set_state(CoreState::Starting, Some(store), None);
                    }
                    return Some(opened);
                }
            }
        }
    }

    fn open(self: &Arc<Self>) -> Option<daily::DailyBackup> {
        if self.meetings.recover().is_err() {
            self.trace("meeting.recovery_failed");
        }
        crate::projects::create::fault::point("store_before_open");
        self.trace("store.open");
        if self.usage.rates_invalid {
            self.trace("usage.rates_invalid");
        }
        let mut opened = Store::open(self.platform.paths.as_ref(), &self.guard);
        let _ = self.reload_environment(false);
        if matches!(&opened, Err(StoreError::Open { status, .. }) if status.state == StoreState::Locked)
        {
            opened = self.wait_for_store()?;
        }
        let opened = opened.and_then(|mut store| {
            store.hold_instance(self.guard.clone());
            store.set_profile_paths(self.platform.paths.clone());
            store.account_reading_fresh_ms = self.accounts.limits.fresh_ms;
            store.fence_admissions(self.lan.fence.clone());
            store.set_usage_sink(self.usage_sink());
            let status = store.status()?;
            let installation_id = store.installation_id();
            let backup = store.daily_backup();
            // Store recovery observes the same opened connection later lent to the dispatcher.
            // Project terminal histories, before recovery restores a terminal (core-ipc 24.2).
            self.pty.set_histories(store.terminal_histories()?);
            // Recovery may start agents, so the accounts' folders are recognised before it.
            if self.renumber_homes(&mut store).is_err() {
                self.trace("account.home_renumber_failed");
            }
            if crate::strictness::presets_upgraded(&store, self.platform.paths.as_ref(), now())
                .is_err()
            {
                self.trace("strictness.upgrade_notice_failed");
            }
            let store = Arc::new(Mutex::new(store));
            recovery::recover(self, &store)?;
            store.lock().expect("store poisoned").retain(now())?;
            Ok((store, status, installation_id, backup))
        });
        match opened {
            Ok((store, status, installation_id, backup)) => {
                let mut slot = self.store.write().expect("store slot poisoned");
                *slot = Some(store.clone());
                drop(slot);
                self.open_reader(&store.lock().expect("store poisoned"));
                let restored = match self.restore_window_close(&store) {
                    Ok((asked, restored)) => {
                        self.restore_pending
                            .store(asked.is_some(), Ordering::Release);
                        *self.restore_asks.lock().expect("window restore poisoned") = asked;
                        restored
                    }
                    Err(_) => {
                        self.trace("window_close.restore_failed");
                        Vec::new()
                    }
                };
                // The window-close result is settled; the recovery writer
                // reconciles before Ready and launches only after it.
                let deferred = gate_restart::prepare(self, &store.lock().expect("store poisoned"));
                let deferred = match deferred {
                    Ok(deferred) => deferred,
                    Err(_) => {
                        self.trace("recovery.gate_prepare_failed");
                        false
                    }
                };
                let reconciled = duty::reconcile(self, &store);
                // Only now is it known which of these agents adehq starts by itself.
                self.tell_restored(&restored);
                let mut held = store.lock().expect("store poisoned");
                // Both have read the intents of the last orderly stop. A start that ends before
                // this leaves them to the next one, which finds what is done already.
                let consumed = if deferred {
                    let told = gate_restart::tell_other_stops(self, &mut held, reconciled.is_ok());
                    reconciled.and(told)
                } else {
                    let told = crate::tasks::ended::untold(self, &mut held);
                    reconciled.and_then(|()| if told { held.clear_drains() } else { Ok(()) })
                };
                drop(held);
                if consumed.is_err() {
                    self.trace("recovery.reconcile_failed");
                }
                self.attachments.reclaim(self, true);
                if self.set_state(CoreState::Ready, Some(status), Some(installation_id)) {
                    self.trace("core.ready");
                    self.pty.wait_changed.notify_waiters();
                    // A cancel of a new project that the last stop interrupted goes on (projects.md 7.4).
                    crate::projects::create::resume_cancels(self);
                    Some(backup)
                } else {
                    self.close_reader();
                    self.store.write().expect("store slot poisoned").take();
                    None
                }
            }
            Err(cause) => {
                // The error itself can name a path, so the trace says only whether another
                // connection's lock caused it.
                self.trace(if cause.busy() {
                    "store.locked"
                } else {
                    "store.failed"
                });
                let status = match cause {
                    StoreError::Open { status, .. } => *status,
                    _ => StoreInfo {
                        state: StoreState::Unavailable,
                        ..self.status_data().store
                    },
                };
                if self.set_state(CoreState::Degraded, Some(status), None) {
                    self.trace("core.degraded");
                }
                None
            }
        }
    }
}

struct Config {
    projects_root: CanonicalPath,
    skip_folder_trust: bool,
    stop_grace: Duration,
    vendor_timeout: Duration,
    limit_room_percent: crate::pick::Room,
    limit_fresh_ms: i64,
    reading_min_interval_ms: i64,
    usage_event_ms: i64,
    move_turn_wait_ms: i64,
    move_confirm_ms: i64,
    handover_confirm: crate::handover::ConfirmDefault,
    handover_build: Duration,
    worker_ended_quiet_ms: i64,
    approval_pending_ms: i64,
    cli_session_ms: i64,
    mail_lease_ms: i64,
    recovery_confirm_ms: i64,
    recovery_watch_ms: i64,
    recovery_retry_ms: i64,
    recovery_tick_ms: i64,
    ring_bytes: usize,
    snapshot_lines: usize,
    remote: crate::remote::Settings,
}

const CONFIG_KEYS: &[&str] = &[
    "config_version",
    "projects_root",
    "skip_folder_trust",
    "stop_grace_ms",
    "vendor_command_timeout_ms",
    "limit_room_percent",
    "limit_fresh_ms",
    "reading_min_interval_ms",
    "usage_event_ms",
    "move_turn_wait_ms",
    "move_confirm_ms",
    "handover_confirm",
    // Accepted for configurations written before PTY note delivery was removed.
    "note_submit_ms",
    "handover_build_ms",
    "worker_ended_quiet_ms",
    "approval_pending_ms",
    "cli_session_ms",
    "mail_lease_ms",
    "recovery_confirm_ms",
    "recovery_watch_ms",
    "recovery_retry_ms",
    "recovery_tick_ms",
    "ring_bytes",
    "snapshot_lines",
    "relay_url",
    "app_url",
];

impl Config {
    fn read(platform: &Platform) -> Result<Self, StartError> {
        let path = platform.paths.dirs().config.join("config.toml");
        let invalid = |detail: String| {
            StartError::new(
                1,
                json!({"error": "invalid_config", "file": path, "detail": detail}),
            )
        };
        let file = Self::read_file(&path).map_err(&invalid)?;
        Self::read_table(platform, &file, invalid)
    }

    fn read_file(path: &Path) -> Result<toml::Table, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str::<toml::Table>(&text).map_err(|error| {
                let offset = error.span().map_or(0, |span| span.start);
                let line = text
                    .bytes()
                    .take(offset)
                    .filter(|byte| *byte == b'\n')
                    .count()
                    + 1;
                let key = text
                    .lines()
                    .nth(line - 1)
                    .or_else(|| text.lines().last())
                    .and_then(|source| source.split_once('='))
                    .map(|(key, _)| key.trim().trim_matches(['\'', '"']))
                    .filter(|key| CONFIG_KEYS.contains(key));
                match key {
                    Some(key) => format!("{key} at line {line}: {}", error.message()),
                    None => format!("line {line}: {}", error.message()),
                }
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
            Err(error) => Err(error.to_string()),
        }
    }

    fn read_table(
        platform: &Platform,
        file: &toml::Table,
        invalid: impl Fn(String) -> StartError,
    ) -> Result<Self, StartError> {
        let version = match file.get("config_version") {
            Some(value) => value
                .as_integer()
                .ok_or_else(|| invalid("config_version must be an integer".into()))?,
            None => 1,
        };
        match version {
            1 => Self::read_v1(platform, file, invalid),
            _ => Err(invalid(format!(
                "config_version {version} is unsupported by this core (supports 1)"
            ))),
        }
    }

    fn read_v1(
        platform: &Platform,
        file: &toml::Table,
        invalid: impl Fn(String) -> StartError,
    ) -> Result<Self, StartError> {
        for key in file.keys() {
            if !CONFIG_KEYS.contains(&key.as_str()) {
                return Err(invalid(format!("unknown config key {key:?}")));
            }
        }
        let root = match file.get("projects_root") {
            Some(value) => PathBuf::from(
                value
                    .as_str()
                    .ok_or_else(|| invalid("projects_root must be a string".into()))?,
            ),
            None => platform.paths.projects_root_default(),
        };
        if !root.is_absolute() {
            return Err(invalid("projects_root must be absolute".into()));
        }
        let projects_root = platform
            .paths
            .canonicalize(&root)
            .map_err(|error| invalid(format!("projects_root: {error}")))?;
        let number = |key: &str, default, min, max| match file.get(key) {
            Some(value) => value
                .as_integer()
                .filter(|value| (min..=max).contains(value))
                .ok_or_else(|| invalid(format!("{key} must be an integer from {min} to {max}"))),
            None => Ok(default),
        };
        let text = |key: &str, default: &'static str| match file.get(key) {
            Some(value) => value
                .as_str()
                .ok_or_else(|| invalid(format!("{key} must be a string"))),
            None => Ok(default),
        };
        let remote = crate::remote::Settings::parse(
            text("relay_url", crate::remote::DEFAULT_RELAY_URL)?,
            text("app_url", crate::remote::DEFAULT_APP_URL)?,
        )
        .map_err(&invalid)?;
        let skip_folder_trust = match file.get("skip_folder_trust") {
            Some(value) => value
                .as_bool()
                .ok_or_else(|| invalid("skip_folder_trust must be a boolean".into()))?,
            None => true,
        };
        Ok(Self {
            projects_root,
            skip_folder_trust,
            stop_grace: Duration::from_millis(number("stop_grace_ms", 3_000, 0, 10_000)? as u64),
            vendor_timeout: Duration::from_millis(number(
                "vendor_command_timeout_ms",
                15_000,
                1,
                15_000,
            )? as u64),
            // An absent key stays absent: only then the two bounds of room differ (pick.md).
            limit_room_percent: crate::pick::Room(
                file.contains_key("limit_room_percent")
                    .then(|| number("limit_room_percent", 0, 0, 100))
                    .transpose()?
                    .map(|percent| percent as u8),
            ),
            limit_fresh_ms: number("limit_fresh_ms", 300_000, 1, i64::MAX)?,
            reading_min_interval_ms: number("reading_min_interval_ms", 60_000, 1, i64::MAX)?,
            usage_event_ms: number("usage_event_ms", 10_000, 1, i64::MAX)?,
            move_turn_wait_ms: number("move_turn_wait_ms", 600_000, 1, i64::MAX)?,
            move_confirm_ms: number("move_confirm_ms", 120_000, 1, i64::MAX)?,
            ring_bytes: number("ring_bytes", 2_097_152, 262_144, 67_108_864)? as usize,
            // A snapshot carries at most the lines the terminal's emulator
            // keeps, and by default all of them (core-ipc 5.2, 24.1).
            snapshot_lines: number(
                "snapshot_lines",
                crate::pty::MAX_HISTORY as i64,
                0,
                crate::pty::MAX_HISTORY as i64,
            )? as usize,
            worker_ended_quiet_ms: number("worker_ended_quiet_ms", 300_000, 1, i64::MAX)?,
            approval_pending_ms: number(
                "approval_pending_ms",
                crate::control::approvals::DEFAULT_PENDING_MS,
                1,
                i64::MAX,
            )?,
            cli_session_ms: number(
                "cli_session_ms",
                crate::control::sessions::DEFAULT_SESSION_MS,
                1,
                i64::MAX,
            )?,
            mail_lease_ms: number("mail_lease_ms", 600_000, 1, i64::MAX)?,
            recovery_confirm_ms: number("recovery_confirm_ms", 60_000, 1, i64::MAX)?,
            recovery_watch_ms: number("recovery_watch_ms", 600_000, 1, i64::MAX)?,
            recovery_retry_ms: number("recovery_retry_ms", 10_000, 1, i64::MAX)?,
            recovery_tick_ms: number("recovery_tick_ms", 1_000, 10, 86_400_000)?,
            handover_build: Duration::from_millis(
                number("handover_build_ms", 30_000, 1, 900_000)? as u64
            ),
            handover_confirm: crate::handover::ConfirmDefault::parse(text(
                "handover_confirm",
                "other_client",
            )?)
            .ok_or_else(|| {
                invalid("handover_confirm must be other_client, always or never".into())
            })?,
            remote,
        })
    }
}

/// Run the service until the platform requests an ordered stop. The platform
/// is supplied by the caller, so the fake and native endpoints share this path.
pub fn run(platform: Platform, options: Options) -> Result<(), StartError> {
    run_with_limits(platform, options, ipc::default_limits())
}

/// Keep child hook binaries on the isolated endpoint used by the test service. `install_origin`
/// names the origin client install scripts are fetched from instead of the vendors' hosts
/// (accounts.md 2.7); a release build has no such entry point.
#[cfg(feature = "test-loopback")]
pub fn run_test_instance(
    platform: Platform,
    loopback: LoopbackOptions,
    suffix: String,
    install_origin: Option<String>,
) -> Result<(), StartError> {
    let root = loopback.test_root.clone();
    run_service(
        platform,
        Options {
            loopback: Some(loopback),
        },
        ipc::default_limits(),
        None,
        move |service| {
            service
                .hook_test_instance
                .set((root, suffix))
                .expect("new service");
            if let Some(origin) = install_origin {
                service
                    .accounts
                    .installs
                    .origin
                    .set(origin)
                    .expect("new service");
            }
        },
    )
}

/// A test service that fetches a client's install script from `origin` instead of the vendor's
/// host (accounts.md 2.7). A release build has no such entry point, so no mirror can be named.
#[cfg(feature = "test-loopback")]
pub fn run_with_install_origin(platform: Platform, origin: String) -> Result<(), StartError> {
    run_service(
        platform,
        Options::default(),
        ipc::default_limits(),
        None,
        move |service| {
            service
                .accounts
                .installs
                .origin
                .set(origin)
                .expect("new service");
        },
    )
}

/// Same core and key operations, with a loopback vendor and LAN address for hosted tests.
#[cfg(feature = "test-loopback")]
pub fn run_with_account_key_vendor(
    platform: Platform,
    origin: url::Url,
    cleanup_delays: Option<[std::time::Duration; 4]>,
) -> Result<(), StartError> {
    assert_eq!(origin.scheme(), "http");
    assert_eq!(origin.host_str(), Some("127.0.0.1"));
    assert!(origin.username().is_empty() && origin.password().is_none());
    run_service(
        platform,
        Options::default(),
        ipc::default_limits(),
        Some(vec![Ipv4Addr::LOCALHOST]),
        move |service| {
            if let Some(delays) = cleanup_delays {
                service
                    .accounts
                    .key_cleanup_delays
                    .set(delays)
                    .expect("new service");
            }
            service
                .accounts
                .model_catalogs
                .key_vendor
                .set(origin)
                .expect("new service");
        },
    )
}

/// Use a local npm registry in managed Claude service tests.
#[cfg(feature = "test-loopback")]
pub fn run_with_claude_registry(platform: Platform, registry: url::Url) -> Result<(), StartError> {
    assert_eq!(registry.scheme(), "http");
    assert_eq!(registry.host_str(), Some("127.0.0.1"));
    run_service(
        platform,
        Options::default(),
        ipc::default_limits(),
        None,
        move |service| {
            service
                .claude_test_registry
                .set(registry)
                .expect("new service");
        },
    )
}

/// Use the fake PTY's process table to observe Codex's native launch in service tests.
#[cfg(feature = "test-loopback")]
pub fn run_with_codex_processes(
    platform: Platform,
    processes: Arc<dyn crate::homes::codex_process::Procs + Send + Sync>,
) -> Result<(), StartError> {
    run_service(
        platform,
        Options::default(),
        ipc::default_limits(),
        None,
        move |service| {
            assert!(
                service.codex_processes.set(processes).is_ok(),
                "new service"
            );
        },
    )
}

pub(crate) fn run_with_limits(
    platform: Platform,
    options: Options,
    limits: Limits,
) -> Result<(), StartError> {
    run_service(platform, options, limits, None, |_| ())
}

/// `lan_addresses` replaces the machine's home-network addresses for the LAN listener; tests bind
/// loopback with it. `serving` gets the service once it serves, for tests that hold its queues.
pub(crate) fn run_service(
    platform: Platform,
    options: Options,
    limits: Limits,
    lan_addresses: Option<Vec<Ipv4Addr>>,
    serving: impl FnOnce(&Arc<Service>),
) -> Result<(), StartError> {
    // Reads and keeps the path while the file is certainly the one this core runs from.
    let _ = ade_platform::own_exe();
    let guard = platform
        .lifetime
        .acquire_instance()
        .map_err(StartError::platform)?;
    create_dirs(&platform)?;
    let config = Config::read(&platform)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .thread_name("ade-core-blocking")
        .enable_all()
        .build()
        .map_err(|_| StartError::internal())?;

    // Platform bind may require a reactor context. This is the calling
    // thread, before the runtime starts polling any tasks.
    let endpoint = {
        let _context = runtime.enter();
        platform.ipc.bind(&guard).map_err(StartError::endpoint)?
    };
    #[cfg(feature = "test-loopback")]
    let loopback = options
        .loopback
        .as_ref()
        .map(|settings| ipc::websocket::Listener::bind(settings, platform.paths.as_ref()))
        .transpose()
        .map_err(StartError::endpoint)?;
    #[cfg(not(feature = "test-loopback"))]
    let _ = options;

    #[cfg(feature = "test-loopback")]
    let sockets = {
        let _context = runtime.enter();
        loopback
            .as_ref()
            .map(ipc::websocket::Listener::socket)
            .transpose()
            .map_err(StartError::endpoint)?
    };

    let user = platform.processes.current_user();
    let pty = Manager::new(config.ring_bytes, config.snapshot_lines, config.stop_grace);
    let mut service = Service::new(platform, guard, config.projects_root, limits, pty)?;
    service
        .state
        .get_mut()
        .expect("core state poisoned")
        .skip_folder_trust = Some(config.skip_folder_trust);
    service.load_new_roles_permission();
    if crate::cli::install(&service.platform.paths.dirs().data).is_err() {
        service.trace("cli.install_failed");
    }
    // Git runs with an empty hooks directory (git/runner.rs); make it now, so that no read-only
    // request has to create it. A failure here shows again at the first Git call.
    let _ = service.platform.paths.empty_dir();
    service.accounts.vendor_timeout = config.vendor_timeout;
    service.accounts.limits.room_percent = config.limit_room_percent;
    service.accounts.limits.fresh_ms = config.limit_fresh_ms;
    service.accounts.limits.min_interval_ms = config.reading_min_interval_ms;
    service.usage.events.set_interval(config.usage_event_ms);
    service.accounts.moves.turn_wait = Duration::from_millis(config.move_turn_wait_ms as u64);
    service.accounts.moves.confirm = Duration::from_millis(config.move_confirm_ms as u64);
    service.handover_confirm_default = config.handover_confirm;
    service.handover_build = config.handover_build;
    service.worker_ended_quiet_ms = config.worker_ended_quiet_ms;
    service.approval_pending_ms = config.approval_pending_ms;
    service.cli_session_ms = config.cli_session_ms;
    service.mail.lease_ms = config.mail_lease_ms;
    service.recovery.confirm_ms = config.recovery_confirm_ms;
    service.recovery.watch_ms = config.recovery_watch_ms;
    service.recovery.retry_ms = config.recovery_retry_ms;
    service.recovery.tick_ms = config.recovery_tick_ms;
    service.remote.configure(config.remote);
    #[cfg(feature = "test-loopback")]
    if let Some(settings) = &options.loopback {
        service
            .notifications
            .capture_links(settings.port_file.with_extension("notification.json"));
    }
    if let Some(addresses) = lan_addresses {
        service.lan.override_addresses(addresses);
    }
    let service = Arc::new(service);
    let _ = service.self_weak.set(Arc::downgrade(&service));
    let _ = service.runtime_handle.set(runtime.handle().clone());
    service
        .guard
        .set_phase(InstancePhase::Serving)
        .map_err(StartError::platform)?;
    service
        .platform
        .lifetime
        .notify_ready()
        .map_err(StartError::platform)?;
    service.trace("endpoint.serving");
    tracing::info!("IPC listener ready");
    serving(&service);

    let io = Acceptors {
        local: endpoint,
        user,
        #[cfg(feature = "test-loopback")]
        loopback: loopback.zip(sockets),
    };
    let result = runtime.block_on(supervise(service, io));
    // Dropping a Tokio runtime waits without a deadline for blocking tasks.
    runtime.shutdown_background();
    result
}

fn create_dirs(platform: &Platform) -> Result<(), StartError> {
    let dirs = platform.paths.dirs();
    let rendezvous = platform.paths.rendezvous().map_err(StartError::platform)?;
    for (role, path) in [
        ("config", &dirs.config),
        ("state", &dirs.state),
        ("data", &dirs.data),
        ("cache", &dirs.cache),
        ("logs", &dirs.logs),
        ("runtime", &rendezvous.runtime_dir),
    ] {
        platform.paths.ensure_private_dir(path).map_err(|error| {
            StartError::new(
                5,
                json!({"error": "state_dir_unavailable", "dir": role, "detail": error.to_string()}),
            )
        })?;
    }
    Ok(())
}

struct Acceptors {
    local: Box<dyn IpcListener>,
    user: ade_platform::UserId,
    #[cfg(feature = "test-loopback")]
    loopback: Option<(ipc::websocket::Listener, tokio::net::TcpListener)>,
}

/// The next local connection. An error that passes, such as the limit of open descriptors, does not
/// end the core with every agent in it: the core waits and accepts again (platform.md 2.2). The
/// pause belongs to this future, so the loop takes a stop during it. `failing` outlives the future,
/// which each other event of the loop drops: one trace marker for a row of errors.
async fn accept_local(
    service: &Service,
    listener: &mut dyn IpcListener,
    pause: Duration,
    failing: &mut bool,
) -> Result<IpcConnection, PlatformError> {
    loop {
        match listener.accept().await {
            Err(error) if accept_error_passes(&error) => {
                if !std::mem::replace(failing, true) {
                    service.trace("endpoint.accept_waits");
                }
                tokio::time::sleep(pause).await;
            }
            result => {
                *failing = false;
                return result;
            }
        }
    }
}

/// A timer of `supervise` that works on a blocking thread. No pass starts while the last one still
/// runs: where another program holds the database, passes would queue up for the core's store
/// lock, each to wait for that program in its turn, and a person's request behind them. For the
/// same reason the timer rests after a pass that met such a database, so no request stands behind
/// two passes of one timer. What a pass that did not start would have done is still owed to the
/// next one.
#[derive(Default)]
struct Timer(Arc<tokio::sync::Mutex<Option<Instant>>>);

impl Timer {
    fn pass(
        &self,
        clients: &mut JoinSet<()>,
        service: &Arc<Service>,
        work: impl FnOnce(&Arc<Service>) + Send + 'static,
    ) {
        // This lock is let go on every way out of the pass, and a panic does not poison it.
        let Ok(mut rests_until) = self.0.clone().try_lock_owned() else {
            return;
        };
        if rests_until.is_some_and(|until| Instant::now() < until) {
            return;
        }
        let service = service.clone();
        clients.spawn_blocking(move || {
            *rests_until = None;
            let ((), attempt) = store_attempt(|| work(&service));
            if attempt.held {
                *rests_until = Some(Instant::now() + REFUSED_PAUSE);
            }
        });
    }
}

async fn supervise(service: Arc<Service>, mut io: Acceptors) -> Result<(), StartError> {
    let machine = tokio::spawn(machine::sample(Arc::downgrade(&service)));
    let visible_limits = tokio::spawn(crate::usage::visible::run(Arc::downgrade(&service)));
    let dispatch_queue = tokio::spawn(crate::pty::watch_dispatch_queue(Arc::downgrade(&service)));
    let codex_task_starts = tokio::spawn(crate::pty::watch_codex_task_starts(Arc::downgrade(
        &service,
    )));
    let ci = tokio::spawn(crate::tasks::ci_receipts::poll_open_heads(Arc::downgrade(
        &service,
    )));
    let opener = service.clone();
    let mut init = tokio::task::spawn_blocking(move || opener.open());
    let mut initialized = false;
    let mut cleanup = None;
    let mut clients = JoinSet::new();
    let mut stop = service.platform.lifetime.stop_requested();
    let period = Duration::from_secs(3600);
    let mut retention = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    retention.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut daily_tick = tokio::time::interval(Duration::from_secs(60));
    daily_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut daily_schedule = daily::Schedule::default();
    let mut daily_backup = JoinSet::new();
    let mut ready_backup = None;
    let stop_daily = Arc::new(AtomicBool::new(false));
    service.lan.boot(&service);
    service.remote.boot(&service);
    let lan_period = crate::lan::REFRESH_PERIOD;
    let mut lan_refresh =
        tokio::time::interval_at(tokio::time::Instant::now() + lan_period, lan_period);
    lan_refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // homes.md 1.8: journal recovery after a start, and waiting projections once their client
    // has stopped (after a generation's exit).
    let mut projection_tick = tokio::time::interval(std::time::Duration::from_secs(15));
    projection_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // tasks.md 3.2: delivery leases.
    let mut mail_tick = tokio::time::interval(Duration::from_millis(500));
    mail_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // recovery.md: the native writer's due episodes.
    let recovery_period = Duration::from_millis(service.recovery.tick_ms.unsigned_abs());
    let mut recovery_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + recovery_period,
        recovery_period,
    );
    recovery_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let [records, lan, folders, projections] = std::array::from_fn(|_| Timer::default());
    let [mail, limits, payers, asked, blocks, duties, gate_restarts] =
        std::array::from_fn(|_| Timer::default());
    let accept_pause = ACCEPT_PAUSE;
    #[cfg(test)]
    let accept_pause = service.accept_pause.get().copied().unwrap_or(accept_pause);
    let mut accept_failing = false;
    let result = loop {
        tokio::select! {
            _ = &mut stop => break Ok(()),
            result = &mut init, if !initialized => {
                initialized = true;
                let Ok(backup) = result else {
                    break Err(StartError::internal());
                };
                ready_backup = backup;
                let settling = service.clone();
                clients.spawn_blocking(move || settling.settle_homes());
                let asks = service.restore_asks.lock().expect("window restore poisoned").take();
                if let Some(asks) = asks {
                    let restoring = service.clone();
                    clients.spawn_blocking(move || {
                        if restoring.restore_asked(asks).is_err() {
                            restoring.trace("window_close.restore_failed");
                        }
                    });
                }
                cleanup = Some(tokio::spawn(cleanup::run(
                    Arc::downgrade(&service),
                    service.cleanup.clone(),
                )));
            }
            result = accept_local(
                &service,
                io.local.as_mut(),
                accept_pause,
                &mut accept_failing,
            ) => {
                match result {
                    Ok(peer) if peer.peer.user == io.user => {
                        clients.spawn(connection(service.clone(), Local::new(peer.stream), Authentication::LocalPeer {
                            pid: peer.peer.pid,
                            parent: peer.peer.pid.and_then(crate::homes::codex_process::hook_host_of),
                        },
                            Duration::from_millis(service.limits.hello_timeout_ms)));
                    }
                    Ok(_) | Err(PlatformError::PeerRejected { .. }) => {}
                    Err(error) => break Err(StartError::endpoint(error)),
                }
            }
            stream = accept_websocket(
                #[cfg(feature = "test-loopback")]
                io.loopback.as_ref().map(|(_, socket)| socket),
            ) => {
                #[cfg(feature = "test-loopback")]
                match stream {
                    Ok(stream) => io.loopback.as_ref().expect("bound loopback").0
                        .spawn(service.clone(), stream, &mut clients),
                    Err(error) => break Err(StartError::endpoint(error)),
                }
                #[cfg(not(feature = "test-loopback"))]
                match stream {}
            }
            _ = retention.tick() => {
                records.pass(&mut clients, &service, |service| service.prune_expired_records());
            }
            _ = daily_tick.tick(), if ready_backup.is_some() && daily_backup.is_empty() => {
                let at = Utc::now();
                if let Some(backup) = ready_backup.as_ref()
                    && daily_schedule.start(at.date_naive(), Instant::now())
                {
                    let backup = backup.clone();
                    let service = service.clone();
                    let stopping = stop_daily.clone();
                    daily_backup.spawn_blocking(move || backup.run_until_stopped(
                        service.platform.paths.as_ref(),
                        &service.guard,
                        at,
                        DAILY_BACKUP_BUDGET,
                        &stopping,
                    ));
                }
            }
            result = daily_backup.join_next(), if !daily_backup.is_empty() => {
                if matches!(result, Some(Ok(Ok(_)))) {
                    daily_schedule.complete();
                } else {
                    service.trace("store.daily_backup_failed");
                }
            }
            _ = lan_refresh.tick() => {
                lan.pass(&mut clients, &service, |service| service.lan.refresh(service));
            }
            _ = projection_tick.tick() => {
                folders.pass(&mut clients, &service, |service| service.follow_main_folders());
                projections.pass(&mut clients, &service, |service| service.projection_tick());
            }
            _ = mail_tick.tick() => {
                mail.pass(&mut clients, &service, Service::mail_tick);
            }
            _ = recovery_tick.tick(), if initialized => {
                // Each on a thread of its own: a vendor's reader can take seconds.
                limits.pass(&mut clients, &service, |service| service.pty.look_at_limits(service));
                payers.pass(&mut clients, &service, |service| service.pty.ask_who_pays(service));
                asked.pass(&mut clients, &service, |service| {
                    service.pty.says_who_is_asked(service);
                    service.pty.tells_of_silence(service);
                });
                blocks.pass(&mut clients, &service, |service| {
                    crate::pty::lifecycle::managed_plan::follow_holds(service);
                    crate::pty::lifecycle::managed_plan::follow_ends(service);
                    crate::ipc::dispatch::refused_starts::refresh(service);
                });
                duties.pass(&mut clients, &service, duty::tick);
                gate_restarts.pass(&mut clients, &service, gate_restart::tick);
            }
            _ = clients.join_next(), if !clients.is_empty() => {}
        }
    };

    let asked_to_stop = Instant::now();
    // First, so that whoever hears of the stop below as a client without an answer finds it here.
    service.pty.begin_stop();
    // No client starts in an account's folder any more. One that runs there ends by itself.
    service.accounts.folders.begin_stop();
    stop_daily.store(true, Ordering::Relaxed);
    daily_backup.abort_all();
    machine.abort();
    ci.abort();
    visible_limits.abort();
    dispatch_queue.abort();
    codex_task_starts.abort();
    // A pass that runs now ends by itself at its next folder.
    if let Some(cleanup) = cleanup {
        cleanup.abort();
    }
    service.ci_receipts.stop();
    service.mail.waits.stop();
    drop(stop);
    service.set_state(CoreState::Stopping, None, None);
    service.lan.shutdown();
    let remote = service.remote.shutdown();
    service.meetings.stop();
    // A running installer is stopped, and its staged script removed, before the process ends.
    service.accounts.installs.begin_stop();
    let shutdown_deadline = tokio::time::Instant::now() + SHUTDOWN_BUDGET;
    let stopped = tokio::time::timeout_at(shutdown_deadline, async {
        let stopping = service.clone();
        let notified = tokio::task::spawn_blocking(move || {
            let phase = stopping.guard.set_phase(InstancePhase::Stopping);
            let notify = stopping.platform.lifetime.notify_stopping();
            stopping.trace("core.stopping");
            phase.and(notify).map_err(StartError::platform)
        })
        .await
        .map_err(|_| StartError::internal())?;
        let drained = tokio::time::timeout(REQUEST_DRAIN, async {
            let _drained = service.active_requests.write().await;
            if !initialized {
                let _ = init.await;
            }
        })
        .await;
        if drained.is_err() {
            service.trace("requests.drain_timeout");
        }
        let stopping = service.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            let terminals = stopping.pty.stop_all(&stopping);
            let restore = stopping.commit_window_close();
            if restore.is_err() {
                stopping.trace("window_close.commit_failed");
            }
            terminals && restore.unwrap_or(false)
        })
        .await
        .map_err(|_| StartError::internal())?;
        let installing = service.clone();
        let (idle, meeting) = tokio::join!(
            tokio::task::spawn_blocking(move || {
                installing.accounts.installs.wait_idle(INSTALL_STOP_BOUND)
            }),
            tokio::time::timeout(INSTALL_STOP_BOUND, service.meetings.wait_idle()),
        );
        let idle = idle.map_err(|_| StartError::internal())?;
        if !idle {
            service.trace("account.install.stop_timeout");
        }
        if meeting.is_err() {
            service.trace("meeting.stop_timeout");
        }
        let telling = service.clone();
        tokio::task::spawn_blocking(move || telling.approvals.stopping(&telling))
            .await
            .map_err(|_| StartError::internal())?;
        service.hub.shutdown();
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            while clients.join_next().await.is_some() {}
        })
        .await;
        clients.shutdown().await;
        if let Some(endpoint) = remote {
            let _ = tokio::time::timeout(crate::remote::CLOSE_BOUND, endpoint.close()).await;
        }

        // Terminal and client shutdown can proceed while a backup finishes its
        // current filesystem operation. The store stays open until it joins.
        while daily_backup.join_next().await.is_some() {}
        service.accounts.limits.drain_codex_reads().await;
        let closing = service.clone();
        let prepared = prepared && notified.is_ok() && result.is_ok();
        tokio::task::spawn_blocking(move || {
            drop(io);
            closing.close_reader();
            let store = closing.store.write().expect("store slot poisoned").take();
            let closed = match store {
                None => true,
                Some(store) => {
                    take_store_for_shutdown(&closing, store, shutdown_deadline.into_std())
                        .is_some_and(|store| {
                            store
                                .into_inner()
                                .expect("store poisoned")
                                .close_for_shutdown()
                                .is_ok()
                        })
                }
            };
            if closed {
                closing.trace("store.closed");
                if prepared {
                    let held_client = closing.accounts.folders.still_running().and_then(|client| {
                        match serde_json::to_value(client).ok()? {
                            Value::String(id) => Some(id),
                            _ => None,
                        }
                    });
                    if closing
                        .guard
                        .set_shutdown_ready(ShutdownReady { held_client })
                        .is_err()
                    {
                        closing.trace("core.shutdown_ready_failed");
                    }
                }
            } else {
                closing.trace("store.close_unconfirmed");
            }
            closing.platform.trace.flush(Duration::from_secs(2));
        })
        .await
        .map_err(|_| StartError::internal())?;
        notified
    })
    .await;
    // The end of this process would end them too, and a renewal of the sign-in with them.
    let folders = service.accounts.folders.clone();
    let left = ACCOUNT_CLIENT_STOP_BOUND.saturating_sub(asked_to_stop.elapsed());
    let ended = tokio::task::spawn_blocking(move || folders.wait_idle(left)).await;
    if !ended.unwrap_or(false) {
        service.trace("account.client_stop_timeout");
        service.platform.trace.flush(Duration::from_secs(1));
    }
    match stopped {
        Ok(outcome) => result.and(outcome),
        Err(_) => {
            service.hub.shutdown();
            Err(StartError::stop_timeout())
        }
    }
}

/// A quota read can drain before its caller releases an outer store handle.
fn take_store_for_shutdown(
    service: &Service,
    store: Arc<Mutex<Store>>,
    shutdown_deadline: Instant,
) -> Option<Mutex<Store>> {
    let mut held = match Arc::try_unwrap(store) {
        Ok(store) => return Some(store),
        Err(store) => store,
    };
    service.trace("store.close_wait_begin");
    let started = Instant::now();
    let deadline = (started + STORE_CLOSE_RECHECK_BOUND).min(shutdown_deadline);
    let store = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break None;
        }
        std::thread::sleep(left.min(STORE_CLOSE_RECHECK_INTERVAL));
        match Arc::try_unwrap(held) {
            Ok(store) => break Some(store),
            Err(store) => held = store,
        }
    };
    service.platform.trace.emit(
        &format!("ade-core waited_ms={}", started.elapsed().as_millis()),
        None,
        Stage::Core("store.close_wait_end"),
    );
    store
}

#[cfg(feature = "test-loopback")]
async fn accept_websocket(
    listener: Option<&tokio::net::TcpListener>,
) -> std::io::Result<tokio::net::TcpStream> {
    match listener {
        Some(listener) => listener.accept().await.map(|(stream, _)| stream),
        None => std::future::pending().await,
    }
}

#[cfg(not(feature = "test-loopback"))]
async fn accept_websocket() -> std::convert::Infallible {
    std::future::pending().await
}

pub(crate) fn now() -> i64 {
    Utc::now().timestamp_millis()
}

pub(crate) fn timestamp(millis: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(millis)
        .unwrap_or(DateTime::UNIX_EPOCH)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(crate) fn basename(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(path)
}

/// The `snapshot_lines` of an empty `config.toml`, for the terminal history
/// test in `pty` (core-ipc 5.2, ADE-39).
#[cfg(test)]
pub(crate) fn default_snapshot_lines() -> usize {
    use ade_platform::fake::{FakeConfig, platform};

    let root = tempfile::tempdir().expect("temporary directory");
    let (platform, _) = platform(FakeConfig::new(root.path())).expect("fake platform");
    let config_dir = &platform.paths.dirs().config;
    platform
        .paths
        .ensure_private_dir(config_dir)
        .expect("config directory");
    std::fs::write(config_dir.join("config.toml"), "").expect("empty config");
    Config::read(&platform)
        .expect("default config")
        .snapshot_lines
}

#[cfg(test)]
mod config_tests {
    use super::*;
    use ade_platform::fake::{FakeConfig, platform};

    fn with_config(contents: &str, check: impl FnOnce(&Platform, &Path)) {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let config_dir = &platform.paths.dirs().config;
        platform.paths.ensure_private_dir(config_dir).unwrap();
        let path = config_dir.join("config.toml");
        std::fs::write(&path, contents).unwrap();
        check(&platform, &path);
    }

    #[test]
    fn missing_config_version_reads_version_one_settings() {
        with_config(
            "stop_grace_ms = 1500\nring_bytes = 524288\nsnapshot_lines = 500\n",
            |platform, _| {
                let config = Config::read(platform).unwrap();
                assert_eq!(config.stop_grace, Duration::from_millis(1500));
            },
        );
    }

    #[test]
    fn version_one_rejects_misspelled_keys() {
        with_config("project_root = '/srv/code'\n", |platform, path| {
            let error = Config::read(platform).err().expect("misspelled key");
            let report: Value = serde_json::from_str(&error.to_string()).unwrap();
            assert_eq!(report["error"], "invalid_config");
            assert_eq!(report["file"], path.to_str().unwrap());
            assert!(
                report["detail"].as_str().unwrap().contains("project_root"),
                "{report}"
            );
        });
    }

    #[test]
    fn newer_config_version_reports_the_file_and_key() {
        with_config("config_version = 2\n", |platform, path| {
            let error = Config::read(platform).err().expect("unsupported version");
            let report: Value = serde_json::from_str(&error.to_string()).unwrap();
            assert_eq!(report["error"], "invalid_config");
            assert_eq!(report["file"], path.to_str().unwrap());
            assert!(
                report["detail"]
                    .as_str()
                    .unwrap()
                    .contains("config_version 2"),
                "{report}"
            );
        });
    }
}
