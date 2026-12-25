use std::{
    ffi::OsString,
    future::Future,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use ade_platform::{
    BootId, Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, ProcessSupervisor,
    ProcessTree, RecordedTree, Signal, Survivors, UnitState, can_kill_recovery_survivors,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

use super::{
    Failure, INVENTORY, Package, Slot, Store, install::executable, read_state, remove_file,
};

const PROCESS: &str = "process.json";
const READY_BOUND: Duration = Duration::from_secs(30);
const READY_EXIT_CHECK: Duration = Duration::from_millis(50);
const STOP_GRACE: Duration = Duration::from_secs(2);
const RECOVERY_GRACE: Duration = Duration::from_secs(2);
const RECOVERY_BACKOFF: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, Debug)]
pub enum StartPackage {
    Active,
    Staged,
    Previous,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProcessState {
    Stopped,
    Running { version: String },
    Crashed { version: String, exit: ExitStatus },
    Failed { failure: Failure },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Ownership {
    Starting { boot: String },
    Recorded { tree: RecordedTree },
}

impl Ownership {
    fn boot(&self) -> &str {
        match self {
            Self::Starting { boot } => boot,
            Self::Recorded { tree } => &tree.root.boot,
        }
    }
}

/// One controller per adapter. The store lock stays held while the process is owned.
pub struct Supervisor {
    store: Store,
    processes: Arc<dyn ProcessSupervisor>,
    runtime: String,
    readiness_timeout: Duration,
    running: Option<Running>,
    state: ProcessState,
}

impl Supervisor {
    pub fn new(platform: &Platform, runtime: String) -> Self {
        Self {
            store: Store::new(platform),
            processes: platform.processes.clone(),
            runtime,
            readiness_timeout: READY_BOUND,
            running: None,
            state: ProcessState::Stopped,
        }
    }

    pub(crate) fn with_readiness_timeout(mut self, timeout: Duration) -> Self {
        self.readiness_timeout = timeout;
        self
    }

    /// An unrequested root exit, including exit zero, is a crash for a long-running runtime.
    pub fn status(&mut self) -> ProcessState {
        if let Some(running) = &self.running {
            self.state = match running.tree.try_wait() {
                Ok(Some(exit)) => ProcessState::Crashed {
                    version: running.version.clone(),
                    exit,
                },
                Ok(None) if !matches!(self.state, ProcessState::Failed { .. }) => {
                    ProcessState::Running {
                        version: running.version.clone(),
                    }
                }
                Ok(None) => return self.state.clone(),
                Err(_) => ProcessState::Failed {
                    failure: Failure::Process,
                },
            };
        }
        self.state.clone()
    }

    /// Whether the owned root still runs. Unlike `status` it records nothing, so a caller that
    /// only reads can ask while another call streams.
    pub(super) fn owns_live_root(&self) -> bool {
        !matches!(self.state, ProcessState::Failed { .. })
            && self
                .running
                .as_ref()
                .is_some_and(|running| matches!(running.tree.try_wait(), Ok(None)))
    }

    /// Settle what an earlier core recorded in the slot, without launching. An adapter calls it
    /// before it changes its own state, so a refusal leaves that state as it was.
    pub(super) async fn recover(&self) -> Result<(), Failure> {
        if self.running.is_some() {
            return Err(Failure::Busy);
        }
        let slot = self.store.lock(&self.runtime)?;
        let processes = self.processes.clone();
        tokio::task::spawn_blocking(move || reconcile(&slot, processes.as_ref()))
            .await
            .map_err(|_| Failure::Process)?
    }

    /// The adapter supplies fixed arguments, explicit environment and a readiness check for
    /// the expected loopback service. Package selection changes after that check succeeds.
    pub async fn start<F, Check>(
        &mut self,
        which: StartPackage,
        args: Vec<OsString>,
        env: Environment,
        ready: Check,
    ) -> Result<(), Failure>
    where
        Check: FnOnce(Package) -> F,
        F: Future<Output = Result<(), Failure>>,
    {
        self.start_in(None, which, args, env, ready).await
    }

    /// `start` that Stop can end. Once `stop` turns true the child's tree is stopped as `stop`
    /// does it, the selected package stays as it was and the result is `Cancelled`.
    pub(crate) async fn start_until<F, Check>(
        &mut self,
        stop: &watch::Receiver<bool>,
        which: StartPackage,
        args: Vec<OsString>,
        env: Environment,
        ready: Check,
    ) -> Result<(), Failure>
    where
        Check: FnOnce(Package) -> F,
        F: Future<Output = Result<(), Failure>>,
    {
        let mut stop = stop.clone();
        if *stop.borrow() {
            self.stop()?;
            return Err(Failure::Cancelled);
        }
        self.start(which, args, env, |package| {
            let ready = ready(package);
            async move {
                tokio::select! {
                    biased;
                    Ok(_) = stop.wait_for(|stop| *stop) => Err(Failure::Cancelled),
                    result = ready => result,
                }
            }
        })
        .await
    }

    /// Settle a Stop that came when `start_until` no longer listened: the program had answered,
    /// or had ended by itself.
    pub(crate) fn end_start<T>(&mut self, result: Result<T, Failure>) -> Result<T, Failure> {
        if self.running.is_none() && !matches!(result, Err(Failure::Readiness)) {
            return result;
        }
        self.stop()?;
        Err(Failure::Cancelled)
    }

    /// `start` with a working directory inside the package, for a runtime that resolves its
    /// modules from there.
    pub(super) async fn start_in<F, Check>(
        &mut self,
        directory: Option<&Path>,
        which: StartPackage,
        args: Vec<OsString>,
        env: Environment,
        ready: Check,
    ) -> Result<(), Failure>
    where
        Check: FnOnce(Package) -> F,
        F: Future<Output = Result<(), Failure>>,
    {
        if self.running.is_some() {
            return Err(Failure::Busy);
        }
        let result = self.launch(directory, which, args, env, ready).await;
        match result {
            Ok(running) => {
                self.state = ProcessState::Running {
                    version: running.version.clone(),
                };
                self.running = Some(running);
                Ok(())
            }
            Err(failure) => {
                self.state = if failure == Failure::Cancelled {
                    ProcessState::Stopped
                } else {
                    ProcessState::Failed { failure }
                };
                Err(failure)
            }
        }
    }

    pub fn stop(&mut self) -> Result<(), Failure> {
        if let Some(running) = &mut self.running
            && let Err(failure) = running.stop()
        {
            self.state = ProcessState::Failed { failure };
            return Err(failure);
        }
        self.running = None;
        self.state = ProcessState::Stopped;
        Ok(())
    }

    /// What a core that ends without a stop leaves: the slot lock goes with it, while the tree
    /// keeps running and its record stays in the slot.
    #[cfg(test)]
    pub(super) fn end_without_stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.slot.lock.unlock().expect("slot lock");
            std::mem::forget(running);
        }
        self.state = ProcessState::Stopped;
    }

    /// Clear an ambiguous ownership record after a deliberate adapter or owner check.
    /// The callback confirms the old runtime is quiescent independently of the record.
    /// Observed live processes always block this action. It never signals a process.
    pub fn reset_recovery(
        &mut self,
        confirm_quiescent: impl FnOnce() -> bool,
    ) -> Result<(), Failure> {
        let slot = self.store.lock(&self.runtime)?;
        if let Some(ownership) = read_state::<Ownership>(&slot.path.join(PROCESS))? {
            if !rebooted(self.processes.as_ref(), &ownership) {
                if let Ownership::Recorded { tree } = ownership {
                    let survivors = inspect(self.processes.as_ref(), &[tree])?;
                    if !survivors.exact.is_empty() || !survivors.related.is_empty() {
                        return Err(Failure::RecoveryRequired);
                    }
                }
                if !confirm_quiescent() {
                    return Err(Failure::RecoveryRequired);
                }
            }
            clear_record(&slot)?;
        }
        self.state = ProcessState::Stopped;
        Ok(())
    }

    pub async fn restart<F, Check>(
        &mut self,
        args: Vec<OsString>,
        env: Environment,
        ready: Check,
    ) -> Result<(), Failure>
    where
        Check: FnOnce(Package) -> F,
        F: Future<Output = Result<(), Failure>>,
    {
        self.stop()?;
        self.start(StartPackage::Active, args, env, ready).await
    }

    async fn launch<F, Check>(
        &self,
        directory: Option<&Path>,
        which: StartPackage,
        args: Vec<OsString>,
        env: Environment,
        ready: Check,
    ) -> Result<Running, Failure>
    where
        Check: FnOnce(Package) -> F,
        F: Future<Output = Result<(), Failure>>,
    {
        super::probe(format!("launch {which:?}"));
        let slot = self.store.lock(&self.runtime)?;
        let processes = self.processes.clone();
        let slot = tokio::task::spawn_blocking(move || {
            reconcile(&slot, processes.as_ref())?;
            Ok::<_, Failure>(slot)
        })
        .await
        .map_err(|_| Failure::Process)??;
        let mut inventory = slot.inventory()?;
        let package = match which {
            StartPackage::Active => inventory.active.clone(),
            StartPackage::Staged => inventory.staged.take(),
            StartPackage::Previous => inventory.previous.clone(),
        }
        .ok_or(Failure::PackageMissing)?;
        let folder = slot.package_dir(&package);
        let spec = LaunchSpec {
            program: executable(&folder, &package.executable)?,
            args,
            cwd: match directory {
                Some(directory) => folder.join(directory),
                None => folder,
            },
            env,
            tag: format!("runtime-{}", Uuid::now_v7()),
            sandbox: None,
        };
        slot.save(
            PROCESS,
            &Ownership::Starting {
                boot: self.processes.boot_id().as_str().into(),
            },
        )?;
        let child = self.processes.spawn_piped(
            &spec,
            PipedStdio {
                stdin: false,
                stdout: false,
                stderr: false,
            },
        );
        let tree = match child {
            Ok(child) => child.tree,
            Err(error) => {
                super::probe(format!("spawn {which:?}: {error:?}"));
                for process in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
                    let held = std::fs::read_dir(process.path().join("fd"))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .any(|file| {
                            std::fs::read_link(file.path()).is_ok_and(|to| to == spec.program)
                        });
                    if held {
                        eprintln!(
                            "PROBE348 spawn held by {:?} {:?}",
                            process.file_name(),
                            std::fs::read_to_string(process.path().join("comm"))
                        );
                    }
                }
                // The Linux platform's spawn worker terminates an abandoned child
                // when it cannot transfer the handle, including on a spawn timeout.
                clear_record(&slot)?;
                return Err(Failure::Process);
            }
        };
        super::probe("spawned");
        // Own the handle before recording or awaiting readiness. Dropping this future
        // stops the pending child and never publishes the staged package.
        let mut running = Running {
            slot,
            tree,
            version: package.version.clone(),
            stopped: false,
        };
        let tree = running.tree.record().map_err(|_| Failure::Process)?;
        running.slot.save(PROCESS, &Ownership::Recorded { tree })?;
        let ready = tokio::time::timeout(self.readiness_timeout, async {
            let exited = async {
                loop {
                    if let Some(exit) = running.tree.try_wait().map_err(|_| Failure::Process)? {
                        super::probe(format!("exit {which:?} before ready: {exit:?}"));
                        return Err(Failure::Readiness);
                    }
                    tokio::time::sleep(READY_EXIT_CHECK).await;
                }
            };
            tokio::select! {
                biased;
                result = exited => result,
                result = ready(package.clone()) => result,
            }
        })
        .await
        .unwrap_or(Err(Failure::Readiness));
        super::probe(format!("ready {ready:?}"));
        if let Err(failure) = ready {
            // Dropping the child would stop it too, but would hide a stop that fails.
            if failure == Failure::Cancelled {
                running.stop()?;
            }
            return Err(failure);
        }
        if running
            .tree
            .try_wait()
            .map_err(|_| Failure::Process)?
            .is_some()
        {
            return Err(Failure::Readiness);
        }
        // A runtime starts its own children while it gets ready, so the record is taken again
        // with every member before success is reported. Recovery after a core restart ends only
        // recorded identities.
        let tree = running.tree.record().map_err(|_| Failure::Process)?;
        running.slot.save(PROCESS, &Ownership::Recorded { tree })?;
        match which {
            StartPackage::Active => {}
            StartPackage::Staged => inventory.previous = inventory.active.replace(package),
            StartPackage::Previous => {
                std::mem::swap(&mut inventory.active, &mut inventory.previous);
            }
        }
        if !matches!(which, StartPackage::Active) {
            running.slot.save(INVENTORY, &inventory)?;
        }
        Ok(running)
    }
}

struct Running {
    slot: Slot,
    tree: Box<dyn ProcessTree>,
    version: String,
    stopped: bool,
}

impl Running {
    fn stop(&mut self) -> Result<(), Failure> {
        if !self.stopped {
            super::probe("stop begins");
            let report = self.tree.stop(Signal::Terminate, STOP_GRACE);
            super::probe(format!("stop ends {report:?}"));
            let report = report.map_err(|_| Failure::Process)?;
            // The macOS `SessionEmpty` is at least what `NoneFound` is: the stop ended the package
            // as far as the platform can see (platform.md 1.5.1, "The scope of `SessionEmpty`").
            if !(report.unit.proves_empty()
                || matches!(report.unit, UnitState::NoneFound | UnitState::SessionEmpty)
                    && report.root != ExitStatus::Unknown)
            {
                return Err(Failure::Process);
            }
            self.stopped = true;
        }
        clear_record(&self.slot)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.stop();
        }
    }
}

fn clear_record(slot: &Slot) -> Result<(), Failure> {
    remove_file(&slot.path.join(PROCESS))?;
    let _ = slot.sync_dir(&slot.path);
    Ok(())
}

fn reconcile(slot: &Slot, processes: &dyn ProcessSupervisor) -> Result<(), Failure> {
    let Some(ownership) = read_state::<Ownership>(&slot.path.join(PROCESS))? else {
        return Ok(());
    };
    if rebooted(processes, &ownership) {
        return clear_record(slot);
    }
    let Ownership::Recorded { tree } = ownership else {
        return Err(Failure::RecoveryRequired);
    };
    let record = [tree];
    let mut survivors = inspect(processes, &record)?;
    // macOS cannot fence PID reuse between the check and the kill, so a survivor there stays
    // for the owner (platform.md 1.5.2).
    if !survivors.related.is_empty()
        || (!survivors.exact.is_empty() && !can_kill_recovery_survivors())
    {
        return Err(Failure::RecoveryRequired);
    }
    for exact in &survivors.exact {
        processes
            .kill_survivor(exact)
            .map_err(|_| Failure::RecoveryRequired)?;
    }
    let deadline = Instant::now() + RECOVERY_GRACE;
    while !survivors.exact.is_empty() && survivors.related.is_empty() && Instant::now() < deadline {
        thread::sleep(RECOVERY_BACKOFF);
        survivors = inspect(processes, &record)?;
    }
    if survivors.complete && survivors.exact.is_empty() && survivors.related.is_empty() {
        clear_record(slot)
    } else {
        Err(Failure::RecoveryRequired)
    }
}

fn rebooted(processes: &dyn ProcessSupervisor, ownership: &Ownership) -> bool {
    processes
        .boot_id()
        .proves_reboot_since(&BootId::parse(ownership.boot()))
}

fn inspect(
    processes: &dyn ProcessSupervisor,
    record: &[RecordedTree; 1],
) -> Result<Survivors, Failure> {
    processes
        .find_survivors(record)
        .map_err(|_| Failure::RecoveryRequired)?
        .pop()
        .ok_or(Failure::RecoveryRequired)
}
