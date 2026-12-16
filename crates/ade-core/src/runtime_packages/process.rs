use std::{ffi::OsString, future::Future, sync::Arc, time::Duration};

use ade_platform::{
    BootId, Environment, ExitStatus, LaunchSpec, PipedStdio, Platform, ProcessSupervisor,
    ProcessTree, RecordedTree, Signal, UnitState,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    Failure, INVENTORY, Package, Slot, Store, install::executable, read_state, remove_file,
};

const PROCESS: &str = "process.json";
const READY_BOUND: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug)]
pub enum StartPackage {
    Active,
    Staged,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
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
    running: Option<Running>,
    state: ProcessState,
}

impl Supervisor {
    pub fn new(platform: &Platform, runtime: String) -> Self {
        Self {
            store: Store::new(platform),
            processes: platform.processes.clone(),
            runtime,
            running: None,
            state: ProcessState::Stopped,
        }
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

    /// The adapter supplies fixed arguments, explicit environment and a readiness check for
    /// the expected loopback service. A staged package is promoted after that check succeeds.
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
        if self.running.is_some() {
            return Err(Failure::Busy);
        }
        let result = self.launch(which, args, env, ready).await;
        match result {
            Ok(running) => {
                self.state = ProcessState::Running {
                    version: running.version.clone(),
                };
                self.running = Some(running);
                Ok(())
            }
            Err(failure) => {
                self.state = ProcessState::Failed { failure };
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
        which: StartPackage,
        args: Vec<OsString>,
        env: Environment,
        ready: Check,
    ) -> Result<Running, Failure>
    where
        Check: FnOnce(Package) -> F,
        F: Future<Output = Result<(), Failure>>,
    {
        let slot = self.store.lock(&self.runtime)?;
        reconcile(&slot, self.processes.as_ref())?;
        let mut inventory = slot.inventory()?;
        let package = match which {
            StartPackage::Active => inventory.active.clone(),
            StartPackage::Staged => inventory.staged.take(),
        }
        .ok_or(Failure::PackageMissing)?;
        let folder = slot.package_dir(&package);
        let spec = LaunchSpec {
            program: executable(&folder, &package.executable)?,
            args,
            cwd: folder,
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
            // A bounded spawn can return before its platform worker finishes. Keep the
            // marker when a timeout makes ownership uncertain.
            Err(ade_platform::PlatformError::Timeout { .. }) => {
                return Err(Failure::RecoveryRequired);
            }
            Err(_) => {
                clear_record(&slot)?;
                return Err(Failure::Process);
            }
        };
        // Own the handle before recording or awaiting readiness. Dropping this future
        // stops the pending child and never publishes the staged package.
        let running = Running {
            slot,
            tree,
            version: package.version.clone(),
            stopped: false,
        };
        let tree = running.tree.record().map_err(|_| Failure::Process)?;
        running.slot.save(PROCESS, &Ownership::Recorded { tree })?;
        tokio::time::timeout(READY_BOUND, async { ready(package.clone()).await })
            .await
            .map_err(|_| Failure::Readiness)??;
        if running
            .tree
            .try_wait()
            .map_err(|_| Failure::Process)?
            .is_some()
        {
            return Err(Failure::Readiness);
        }
        if matches!(which, StartPackage::Staged) {
            inventory.previous = inventory.active.replace(package);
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
            let report = self
                .tree
                .stop(Signal::Terminate, STOP_GRACE)
                .map_err(|_| Failure::Process)?;
            if !(report.unit.proves_empty()
                || report.unit == UnitState::NoneFound && report.root != ExitStatus::Unknown)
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
    if let BootId::Known(boot) = processes.boot_id()
        && ownership.boot() != "unknown"
        && ownership.boot() != boot
    {
        return clear_record(slot);
    }
    let Ownership::Recorded { tree } = ownership else {
        return Err(Failure::RecoveryRequired);
    };
    let record = [tree];
    let inspect = || {
        processes
            .find_survivors(&record)
            .map_err(|_| Failure::RecoveryRequired)?
            .pop()
            .ok_or(Failure::RecoveryRequired)
    };
    let survivors = inspect()?;
    if !survivors.related.is_empty() {
        return Err(Failure::RecoveryRequired);
    }
    for exact in &survivors.exact {
        processes
            .kill_survivor(exact)
            .map_err(|_| Failure::RecoveryRequired)?;
    }
    let final_state = if survivors.exact.is_empty() {
        survivors
    } else {
        inspect()?
    };
    if final_state.complete && final_state.exact.is_empty() && final_state.related.is_empty() {
        clear_record(slot)
    } else {
        Err(Failure::RecoveryRequired)
    }
}
