//! Local caller identity and the lifetime of a role capability.

use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{
    Environment, LaunchSpec, ProcessTree, PtyChild, PtyControl, PtyInput, PtySystem,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    events::ConnectionId,
    ipc::{Caller, Fault},
    store::{Store, StoreError},
    supervisor::{Service, now},
    wire::{
        common::{AuthScheme, CoreState, Error, ErrorCode, Principal, PrincipalKind, StoreState},
        control::{
            ControlAuthenticationReason as Reason, ControlAvailability,
            ControlUnavailableCause as Cause,
        },
        session::Hello,
    },
};

type GenerationKey = (String, u64);

pub(crate) struct Child {
    pub tree: Arc<dyn ProcessTree>,
    pub control: Box<dyn PtyControl>,
    pub input: Box<dyn PtyInput>,
}

impl From<PtyChild> for Child {
    fn from(child: PtyChild) -> Self {
        Self {
            tree: Arc::from(child.tree),
            control: child.control,
            input: child.input,
        }
    }
}

pub(crate) struct SandboxGeneration {
    pub(crate) _proxy: Option<Box<dyn ade_platform::SandboxProxy>>,
}

#[derive(Default)]
pub(crate) struct Roles {
    sandboxes: Mutex<HashMap<GenerationKey, SandboxGeneration>>,
    live: Mutex<HashMap<GenerationKey, Generation>>,
    recovered: Mutex<HashMap<GenerationKey, String>>,
}

struct Generation {
    role_id: String,
    project_id: String,
    /// The tab's processes and, on OpenCode, those of the launch's private server: the agent's
    /// commands run there (adapters.md 6.8).
    trees: Vec<Arc<dyn ProcessTree>>,
    capability: Option<Capability>,
    /// With the process behind each.
    connections: HashMap<ConnectionId, u32>,
}

struct Capability {
    digest: [u8; 32],
    path: PathBuf,
}

/// A role's generation while its processes are started.
pub(crate) struct RoleStart<'a> {
    roles: &'a Roles,
    role_id: String,
    project_id: String,
    key: GenerationKey,
    /// Role control is offered (control.md 3.3).
    controlled: bool,
    /// Here until the first tree is the generation's. A start that ran nothing drops it, and the
    /// file with it.
    capability: Option<Capability>,
}

impl Drop for Capability {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[derive(Clone, Default)]
pub(in crate::ipc) struct Binding {
    pub generation: Option<(String, u64)>,
    pub(in crate::ipc) peer_parent: Option<crate::homes::codex_process::ProcessStamp>,
    session: Option<[u8; 32]>,
    starting_peer: Option<u32>,
    peer: u32,
}

pub(crate) fn availability(pty: &dyn PtySystem) -> ControlAvailability {
    let available = pty.has_cgroup_containment();
    let cause = if available {
        None
    } else if ade_platform::host_os() == ade_platform::HostOs::Linux {
        Some(Cause::NoContainment)
    } else {
        Some(Cause::Platform)
    };
    ControlAvailability { available, cause }
}

pub(crate) fn cli_environment(data: &Path, env: &mut Environment) {
    let bin = data.join("bin");
    let paths = env.get(OsStr::new("PATH")).map(std::env::split_paths);
    let path =
        std::env::join_paths(std::iter::once(bin.clone()).chain(paths.into_iter().flatten()));
    if let Ok(path) = path {
        env.set("PATH", path);
    }
    env.set("ADE_CLI", bin.join("ade"));
}

impl RoleStart<'_> {
    /// Starts one process tree of the generation. A child can connect as soon as it execs, so no
    /// hello is classified until its cgroup and the capability are visible together. The lock is
    /// held for `spawn` alone: it creates a process and waits for nothing that the process does.
    pub(crate) fn start<T, E>(
        &mut self,
        spawn: impl FnOnce() -> Result<(T, Arc<dyn ProcessTree>), E>,
    ) -> Result<T, E> {
        if !self.controlled {
            return spawn().map(|(started, _)| started);
        }
        let mut live = self.roles.live.lock().expect("role capabilities poisoned");
        let (started, tree) = spawn()?;
        live.entry(self.key.clone())
            .or_insert_with(|| Generation {
                role_id: self.role_id.clone(),
                project_id: self.project_id.clone(),
                trees: Vec::new(),
                capability: self.capability.take(),
                connections: HashMap::new(),
            })
            .trees
            .push(tree);
        Ok(started)
    }

    /// Starts the tab itself, the last process of a start.
    pub(crate) fn tab(
        mut self,
        spec: &LaunchSpec,
        sandbox: Option<SandboxGeneration>,
        spawn: impl FnOnce(&LaunchSpec) -> Result<Child, Error<ErrorCode>>,
    ) -> Result<Child, Error<ErrorCode>> {
        let roles = self.roles;
        let (terminal, generation) = self.key.clone();
        self.start(|| {
            let child = roles.spawn_tracked(&terminal, generation, sandbox, || spawn(spec))?;
            let tree = child.tree.clone();
            Ok((child, tree))
        })
    }
}

impl Roles {
    /// Makes the generation's capability and names its file in the environment, before any process
    /// of the generation starts.
    pub(crate) fn prepare(
        &self,
        service: &Service,
        directory: &Path,
        identity: (&str, &str, &str, u64),
        spec: &mut LaunchSpec,
    ) -> Result<RoleStart<'_>, Error<ErrorCode>> {
        let setup_error = || {
            crate::ipc::error(
                crate::wire::common::ErrorCode::SpawnFailed,
                "Could not prepare the private agent directory",
                false,
                serde_json::json!({"platform_code": "agent_settings"}),
            )
        };
        let paths = service.platform.paths.as_ref();
        paths
            .ensure_private_dir(directory)
            .map_err(|_| setup_error())?;
        let (role_id, project_id, terminal_id, generation) = identity;
        let mut start = RoleStart {
            roles: self,
            role_id: role_id.to_owned(),
            project_id: project_id.to_owned(),
            key: (terminal_id.to_owned(), generation),
            controlled: service.control_availability.available,
            capability: None,
        };
        if !start.controlled {
            return Ok(start);
        }
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| setup_error())?;
        let proof = STANDARD.encode(bytes);
        let capability = Capability {
            digest: hash(&proof),
            path: directory.join("control"),
        };
        if crate::lan::records::write_private(paths, &capability.path, proof.as_bytes()).is_err() {
            let _ = std::fs::remove_file(capability.path.with_extension("tmp"));
            return Err(setup_error());
        }
        spec.env.set("ADE_CONTROL_FILE", &capability.path);
        start.capability = Some(capability);
        Ok(start)
    }

    /// Use the supervisor's settled snapshot. Generations with possible
    /// survivors wait for end(), even when the crash lost their tree record.
    pub(crate) fn recover_sandboxes(
        &self,
        service: &Service,
        rows: &[crate::store::GenerationRecord],
    ) {
        if !service
            .platform
            .paths
            .dirs()
            .state
            .join("worktree-sandbox")
            .is_dir()
        {
            return;
        }
        for row in rows {
            if row.ended_at.is_some() && row.survivors == crate::wire::terminals::Survivors::None {
                crate::pty::lifecycle::finish_sandbox(service, &row.terminal_id, row.n);
            }
        }
    }

    pub(in crate::ipc) fn sandboxed(&self, key: &GenerationKey) -> bool {
        self.sandboxes
            .lock()
            .expect("sandbox generations poisoned")
            .contains_key(key)
    }

    // Session containment has no live capability entry. Register before exec
    // in both modes so an immediate hook can resolve the private PID.
    fn spawn_tracked<T, E>(
        &self,
        terminal: &str,
        generation: u64,
        sandbox: Option<SandboxGeneration>,
        spawn: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(sandbox) = sandbox else {
            return spawn();
        };
        let key = (terminal.to_owned(), generation);
        self.sandboxes
            .lock()
            .expect("sandbox generations poisoned")
            .insert(key.clone(), sandbox);
        spawn().inspect_err(|_| {
            self.sandboxes
                .lock()
                .expect("sandbox generations poisoned")
                .remove(&key);
        })
    }

    /// The generation's right ends here: its capability and the connections that used it. Its
    /// processes stay the role's until `end` hears that they are gone.
    pub(crate) fn revoke(&self, service: &Service, terminal: &str, generation: u64) {
        let mut roles = self.live.lock().expect("role capabilities poisoned");
        if let Some(entry) = roles.get_mut(&(terminal.to_owned(), generation)) {
            entry.capability = None;
            for (conn, _) in entry.connections.drain() {
                service.hub.close(conn, Fault::CapabilityRevoked);
            }
        }
    }

    /// `empty`: every process tree of the generation is proved gone.
    pub(crate) fn end(&self, service: &Service, terminal: &str, generation: u64, empty: bool) {
        self.revoke(service, terminal, generation);
        if !empty {
            return;
        }
        let key = (terminal.to_owned(), generation);
        self.live
            .lock()
            .expect("role capabilities poisoned")
            .remove(&key);
        self.recovered
            .lock()
            .expect("recovered roles poisoned")
            .remove(&key);
        let sandbox = self
            .sandboxes
            .lock()
            .expect("sandbox generations poisoned")
            .remove(&key);
        drop(sandbox);
        crate::pty::lifecycle::finish_sandbox(service, terminal, generation);
    }

    pub(crate) fn recover(&self, terminal: &str, generation: u64, path: &str) {
        self.recovered
            .lock()
            .expect("recovered roles poisoned")
            .insert((terminal.into(), generation), path.into());
    }

    fn check_recovered(
        &self,
        service: &Service,
        pid: u32,
        scheme: AuthScheme,
    ) -> Result<(), Fault> {
        for path in self
            .recovered
            .lock()
            .expect("recovered roles poisoned")
            .values()
        {
            match service
                .platform
                .processes
                .recorded_cgroup_contains(path, pid)
            {
                Some(false) => {}
                Some(true) => {
                    return Err(unauthenticated(if scheme == AuthScheme::RoleCapability {
                        Reason::CapabilityUnknown
                    } else {
                        Reason::CapabilityRequired
                    }));
                }
                None => return Err(unauthenticated(Reason::PeerGone)),
            }
        }
        Ok(())
    }

    pub(in crate::ipc) fn connect(
        &self,
        binding: &Binding,
        conn: ConnectionId,
    ) -> Result<(), Fault> {
        if let Some(key) = &binding.generation {
            let mut roles = self.live.lock().expect("role capabilities poisoned");
            let entry = roles
                .get_mut(key)
                .filter(|entry| entry.capability.is_some())
                .ok_or(Fault::CapabilityRevoked)?;
            entry.connections.insert(conn, binding.peer);
        }
        Ok(())
    }

    pub(in crate::ipc) fn disconnect(&self, binding: &Binding, conn: ConnectionId) {
        if let Some(key) = &binding.generation
            && let Some(entry) = self
                .live
                .lock()
                .expect("role capabilities poisoned")
                .get_mut(key)
        {
            entry.connections.remove(&conn);
        }
    }

    /// The processes behind these connections of a tab.
    pub(crate) fn peers(
        &self,
        terminal: &str,
        generation: u64,
        connections: &[ConnectionId],
    ) -> Vec<u32> {
        let live = self.live.lock().expect("role capabilities poisoned");
        let Some(entry) = live.get(&(terminal.to_owned(), generation)) else {
            return Vec::new();
        };
        let peer = |conn| entry.connections.get(conn).copied();
        connections.iter().filter_map(peer).collect()
    }

    fn authenticated_role(
        &self,
        pid: u32,
        scheme: AuthScheme,
        proof: Option<&str>,
    ) -> Result<Option<(GenerationKey, String, String)>, Fault> {
        // Control 3.3: every role generation whose end is not proven. `end` keeps a generation
        // here until a stop proves its unit empty; this branch has no weaker result than a
        // proven `Empty`, so anything else, `NoneFound` included, keeps it.
        let roles = self.live.lock().expect("role capabilities poisoned");
        let mut inside = None;
        'roles: for (key, role) in roles.iter() {
            let generation = key.1.to_string();
            let variables = [
                ("ADE_TERMINAL_ID", key.0.as_str()),
                ("ADE_GENERATION", generation.as_str()),
            ];
            for tree in &role.trees {
                match tree.contains_started_with(pid, &variables) {
                    Some(true) => {
                        inside = Some(key);
                        break 'roles;
                    }
                    Some(false) => {}
                    None => return Err(unauthenticated(Reason::PeerGone)),
                }
            }
        }
        let matched = match scheme {
            AuthScheme::Peer if proof.is_none() => inside.and_then(|key| roles.get_key_value(key)),
            AuthScheme::CliApproval if inside.is_some() => {
                return Err(unauthenticated(Reason::CapabilityRequired));
            }
            AuthScheme::CliApproval => None,
            AuthScheme::RoleCapability => {
                let digest = proof
                    .map(hash)
                    .ok_or_else(|| unauthenticated(Reason::CapabilityUnknown))?;
                let found = roles.iter().find(|(key, role)| {
                    inside.is_none_or(|inside| *key == inside)
                        && role
                            .capability
                            .as_ref()
                            .is_some_and(|cap| matches(&cap.digest, &digest))
                });
                Some(found.ok_or_else(|| unauthenticated(Reason::CapabilityUnknown))?)
            }
            _ => return Err(Fault::Unauthenticated),
        };
        Ok(matched.map(|(key, role)| (key.clone(), role.role_id.clone(), role.project_id.clone())))
    }
}

pub(in crate::ipc) fn local(
    service: &Service,
    hello: &Hello,
    pid: Option<u32>,
) -> Result<(Principal, Binding), Fault> {
    let scheme = hello
        .auth
        .as_ref()
        .map_or(AuthScheme::Peer, |auth| auth.scheme);
    let proof = hello.auth.as_ref().and_then(|auth| auth.proof.as_deref());
    let mut principal = super::super::owner_principal(scheme);
    let mut binding = Binding::default();
    let schemes_need_control =
        matches!(scheme, AuthScheme::RoleCapability | AuthScheme::CliApproval);
    if let Some(cause) = service.control_availability.cause {
        if schemes_need_control {
            return Err(Fault::ControlAuthentication(
                Reason::ControlUnavailable,
                Some(cause),
            ));
        }
        return if scheme == AuthScheme::Peer && proof.is_none() {
            Ok((principal, binding))
        } else {
            Err(Fault::Unauthenticated)
        };
    }
    let pid = pid.ok_or_else(|| unauthenticated(Reason::PeerGone))?;
    // Before `ready` recovery has not named the surviving roles yet, so each request looks again. A
    // degraded core can still get there: it opens a held store once it is free (core-ipc 6.2).
    // The state is read before the check. Read after it, it could already be `ready` although the
    // check came too early to find the role, and the peer would keep the owner's rights.
    if service.status_data().core.state != CoreState::Ready {
        binding.starting_peer = Some(pid);
    }
    service
        .control_roles
        .check_recovered(service, pid, scheme)?;
    let role = service
        .control_roles
        .authenticated_role(pid, scheme, proof)?;
    // Control 3.3: outside every role tab, `peer` is the owner only on a line of the owner's.
    // The role tabs were asked first, so a process of one is its role although its line
    // reaches the core.
    let identified =
        role.is_some() || scheme != AuthScheme::Peer || service.platform.ipc.reaches_owner(pid);
    // Control 3.3: the answers above are about the process that connected only if that process
    // still holds the pid. A pid that another process holds now proves nothing.
    if !service.platform.ipc.same_peer_process(pid) {
        return Err(unauthenticated(Reason::PeerGone));
    }
    if !identified {
        return Err(unauthenticated(Reason::PeerUnidentified));
    }
    if let Some((key, role_id, project_id)) = role {
        let store = service
            .store_handle()
            .ok_or_else(|| unauthenticated(Reason::CapabilityUnknown))?;
        let store = store.lock().expect("store poisoned");
        principal.kind = PrincipalKind::Role;
        let row = match store.role(&role_id) {
            // A hook needs no set, and it drops its report when its hello is refused.
            Err(_) if scheme == AuthScheme::Peer => None,
            row => row.map_err(unreadable)?,
        };
        principal.set = row
            .filter(|role| role.removed_at.is_none())
            .and_then(|role| role.control)
            .map(|saved| saved.set);
        if scheme == AuthScheme::RoleCapability && principal.set.is_none() {
            return Err(unauthenticated(Reason::CapabilityUnknown));
        }
        principal.role_id = Some(role_id);
        principal.project_id = Some(project_id);
        principal.generation = Some(key.1);
        binding.generation = Some(key);
        binding.peer = pid;
    } else if scheme == AuthScheme::CliApproval {
        principal.kind = PrincipalKind::Cli;
        if let Some(proof) = proof {
            let store = session_store(service)?;
            let digest = hash(proof);
            let store = store.lock().expect("store poisoned");
            let session = store
                .control_session_by_proof(&digest)
                .map_err(unreadable)?
                .ok_or_else(|| unauthenticated(Reason::SessionUnknown))?;
            if session.expires_at <= now() {
                return Err(Fault::SessionExpired(session.name));
            }
            principal.project_id = Some(session.project_id);
            principal.set = Some(session.seat);
            principal.session = Some(session.name);
            binding.session = Some(digest);
        }
    }
    Ok((principal, binding))
}

/// The store that knows the sessions. Until the core is ready the caller hears what any request
/// would (core-ipc 1.3), and hears it before its proof is looked at, so the answer says nothing
/// about the session.
fn session_store(service: &Service) -> Result<Arc<Mutex<Store>>, Fault> {
    let status = service.status_data();
    match status.core.state {
        CoreState::Starting => Err(Fault::NotReady),
        CoreState::Degraded => Err(Fault::StoreUnavailable(status.store.state)),
        // A stopping core keeps its store until its connections have ended.
        CoreState::Ready | CoreState::Stopping => service.store_handle().ok_or(Fault::ShuttingDown),
    }
}

/// A failed read of the open store. It says nothing about the caller's session or role, so the
/// caller must not hear that either is gone.
pub(super) fn unreadable(error: StoreError) -> Fault {
    Fault::StoreUnavailable(if error.busy() {
        StoreState::Locked
    } else {
        StoreState::Unavailable
    })
}

impl Binding {
    pub(in crate::ipc) fn admits_generation(&self, terminal_id: &str, generation: u64) -> bool {
        self.generation
            .as_ref()
            .is_some_and(|(terminal, active)| terminal == terminal_id && *active == generation)
    }

    pub(in crate::ipc) fn caller(
        &self,
        service: &Service,
        principal: &Principal,
    ) -> Result<Caller, Fault> {
        if let Some(pid) = self.starting_peer {
            service
                .control_roles
                .check_recovered(service, pid, principal.via)?;
        }
        match principal.kind {
            PrincipalKind::Role => {
                let (terminal, generation) =
                    self.generation.as_ref().ok_or(Fault::CapabilityRevoked)?;
                let role_id = principal.role_id.as_ref().ok_or(Fault::CapabilityRevoked)?;
                let store = service.store_handle().ok_or(Fault::CapabilityRevoked)?;
                let role = store
                    .lock()
                    .expect("store poisoned")
                    .role(role_id)
                    .map_err(unreadable)?
                    .filter(|role| {
                        role.removed_at.is_none() && role.terminal_id.as_ref() == Some(terminal)
                    })
                    .and_then(|role| role.control)
                    .ok_or(Fault::CapabilityRevoked)?;
                if !service
                    .control_roles
                    .live
                    .lock()
                    .expect("role capabilities poisoned")
                    .get(&(terminal.clone(), *generation))
                    .is_some_and(|entry| entry.capability.is_some())
                {
                    return Err(Fault::CapabilityRevoked);
                }
                Ok(Caller::Role {
                    role_id: role_id.clone(),
                    terminal_id: terminal.clone(),
                    generation: *generation,
                    seat: role.set,
                })
            }
            PrincipalKind::Cli => {
                self.check_session(service, principal)?;
                Ok(Caller::Cli {
                    project_id: principal.project_id.clone(),
                    seat: principal.set,
                    session: principal.session.clone(),
                })
            }
            _ => Ok(Caller::Owner),
        }
    }

    pub(in crate::ipc) fn check_session(
        &self,
        service: &Service,
        principal: &Principal,
    ) -> Result<(), Fault> {
        if let Some(digest) = &self.session {
            let store = service.store_handle().ok_or(Fault::CapabilityRevoked)?;
            let session = store
                .lock()
                .expect("store poisoned")
                .control_session_by_proof(digest)
                .map_err(unreadable)?
                .filter(|session| {
                    Some(&session.name) == principal.session.as_ref()
                        && Some(&session.project_id) == principal.project_id.as_ref()
                        && Some(session.seat) == principal.set
                })
                .ok_or(Fault::CapabilityRevoked)?;
            if now() >= session.expires_at {
                return Err(Fault::SessionExpired(session.name));
            }
        }
        Ok(())
    }
}

fn hash(proof: &str) -> [u8; 32] {
    Sha256::digest(proof.as_bytes()).into()
}

fn matches(left: &[u8; 32], right: &[u8; 32]) -> bool {
    bool::from(left.ct_eq(right))
}

fn unauthenticated(reason: Reason) -> Fault {
    Fault::ControlAuthentication(reason, None)
}

#[test]
fn sandbox_is_visible_during_spawn_and_removed_on_failure() {
    let roles = Roles::default();
    let key = ("tab".to_owned(), 2);
    let sandbox = || Some(SandboxGeneration { _proxy: None });
    let failed = roles.spawn_tracked(&key.0, key.1, sandbox(), || {
        assert!(roles.sandboxed(&key));
        Err::<(), _>("failed confirmation")
    });
    assert!(failed.is_err());
    assert!(!roles.sandboxed(&key));
    roles
        .spawn_tracked(&key.0, key.1, sandbox(), || Ok::<_, ()>(()))
        .unwrap();
    assert!(roles.sandboxed(&key));
    assert!(!roles.sandboxed(&("tab".into(), 3)));
}

/// Event: the core opens a held store while an agent that outlived the previous core says hello.
/// The hello looks for the agent's role before recovery has named it, and the core is ready before
/// the hello ends.
#[test]
fn a_peer_checked_just_before_the_core_is_ready_is_checked_again() {
    use std::{
        net::Ipv4Addr,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    use ade_platform::{
        BootId, ExactSurvivor, KillOutcome, PipedChild, PipedStdio, PlatformError, ProcessIdentity,
        ProcessSupervisor, RecordedTree, Survivors, UserId,
        fake::{self, FakeConfig},
    };

    use crate::{
        ipc,
        store::Store,
        supervisor::{Options, run_service},
        wire::common::CoreState,
    };

    const BOUND: Duration = Duration::from_secs(10);

    /// Runs `during_first` inside the first check and answers it as before recovery, and every
    /// later one as after it.
    struct Processes {
        delegate: Arc<dyn ProcessSupervisor>,
        during_first: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl ProcessSupervisor for Processes {
        fn recorded_cgroup_contains(&self, _path: &str, _pid: u32) -> Option<bool> {
            let first = self.during_first.lock().unwrap().take();
            let Some(during) = first else {
                return Some(true);
            };
            during();
            Some(false)
        }

        fn spawn_piped(
            &self,
            spec: &LaunchSpec,
            stdio: PipedStdio,
        ) -> Result<PipedChild, PlatformError> {
            self.delegate.spawn_piped(spec, stdio)
        }

        fn find_survivors(
            &self,
            recorded: &[RecordedTree],
        ) -> Result<Vec<Survivors>, PlatformError> {
            self.delegate.find_survivors(recorded)
        }

        fn kill_survivor(&self, survivor: &ExactSurvivor) -> Result<KillOutcome, PlatformError> {
            self.delegate.kill_survivor(survivor)
        }

        fn current(&self) -> Result<ProcessIdentity, PlatformError> {
            self.delegate.current()
        }

        fn boot_id(&self) -> BootId {
            self.delegate.boot_id()
        }

        fn current_user(&self) -> UserId {
            self.delegate.current_user()
        }
    }

    let root = tempfile::tempdir().unwrap();
    let config = FakeConfig::new(root.path().canonicalize().unwrap());
    let (mut platform, machine) = fake::platform(config).unwrap();
    let previous = machine.another_instance();
    let guard = previous.lifetime.acquire_instance().unwrap();
    drop(Store::open(previous.paths.as_ref(), &guard).unwrap());
    drop(guard);
    let held = rusqlite::Connection::open(previous.paths.dirs().state.join("ade.sqlite3")).unwrap();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();

    let processes = Arc::new(Processes {
        delegate: platform.processes.clone(),
        during_first: Mutex::new(None),
    });
    platform.processes = processes.clone();
    let (send, receive) = mpsc::sync_channel(1);
    let core = thread::spawn(move || {
        run_service(
            platform,
            Options::default(),
            ipc::default_limits(),
            Some(vec![Ipv4Addr::LOCALHOST]),
            |service| send.send(service.clone()).unwrap(),
        )
    });
    let service = receive.recv_timeout(BOUND).unwrap();
    service.control_roles.recover("tab", 1, "survived");
    let opening = service.clone();
    *processes.during_first.lock().unwrap() = Some(Box::new(move || {
        assert_eq!(opening.status_data().core.state, CoreState::Starting);
        drop(held);
        let deadline = Instant::now() + BOUND;
        while opening.status_data().core.state != CoreState::Ready {
            assert!(Instant::now() < deadline, "the core did not open its store");
            thread::sleep(Duration::from_millis(10));
        }
    }));

    let hello: Hello = serde_json::from_value(serde_json::json!({
        "t": "hello",
        "protocol": {"versions": [1]},
        "client": {"name": "test", "version": "1"},
        "features": [],
    }))
    .unwrap();
    let (principal, binding) = local(&service, &hello, Some(4242)).unwrap();
    assert_eq!(service.status_data().core.state, CoreState::Ready);
    assert!(matches!(
        binding.caller(&service, &principal),
        Err(Fault::ControlAuthentication(
            Reason::CapabilityRequired,
            None
        ))
    ));

    drop(service);
    machine.another_instance().lifetime.stop(BOUND).unwrap();
    core.join().unwrap().unwrap();
}
