//! The fake core lifetime (contract section 3): one instance lock and one record per fake machine,
//! shared by every platform instance on it. `start()` runs a simulated core that holds the lock,
//! serves the endpoint (keeping connections open) and stops when asked.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::Instance;
use super::world::{PendingConn, World};
use crate::BoxFuture;
use crate::api::ipc::EndpointAddress;
use crate::api::lifetime::{
    Autostart, CoreLifetime, CoreStatus, DEFAULT_STOP_BUDGET, IfCoreRunning, Installed,
    InstanceGuard, InstanceHold, InstancePhase, InstanceRecord, START_BOUND, StartWait, Started,
    StopCause, Stopped, Supervisor,
};
use crate::api::paths::Paths;
use crate::error::PlatformError;
use crate::types::Signal;

pub(crate) struct FakeLifetime {
    inst: Arc<Instance>,
    paths: Arc<dyn Paths>,
}

impl FakeLifetime {
    pub(crate) fn new(inst: Arc<Instance>, paths: Arc<dyn Paths>) -> Self {
        FakeLifetime { inst, paths }
    }

    fn address(&self) -> Result<EndpointAddress, PlatformError> {
        Ok(self.paths.rendezvous()?.endpoint)
    }

    fn record_for(&self, pid: u32, phase: InstancePhase) -> Result<InstanceRecord, PlatformError> {
        // Separate statements: a lock taken inside the struct literal would live until its end
        // and deadlock with the one `address()` takes.
        let process = self.inst.world.lock().procs[&pid].identity.clone();
        let endpoint = self.address()?;
        Ok(InstanceRecord {
            process,
            endpoint,
            core_version: crate::build_id().to_owned(),
            phase,
            session: None,
            shutdown_ready: None,
        })
    }

    /// The lock holder's record, if the holder is the live process the record names.
    fn live_record(&self) -> Option<InstanceRecord> {
        let state = self.inst.world.lock();
        let (holder, _) = state.core.lock?;
        let record = state.core.record.clone()?;
        let pid = *state.cores.get(&holder)?;
        let alive = state.alive_identity(record.process.pid);
        (pid == record.process.pid && alive.as_ref() == Some(&record.process)).then_some(record)
    }

    fn take_lock(&self) -> Result<InstanceGuard, PlatformError> {
        let record = self.record_for(self.inst.core_pid, InstancePhase::Starting)?;
        let generation = {
            let mut state = self.inst.world.lock();
            if state.core.lock.is_some() {
                let held = state.core.record.clone();
                let live = held
                    .as_ref()
                    .filter(|r| state.alive_identity(r.process.pid).as_ref() == Some(&r.process));
                let (pid, endpoint) = match live {
                    Some(r) => (Some(r.process.pid), r.endpoint.clone()),
                    // This instance's own address, already in `record`; no second lock here.
                    None => (None, record.endpoint.clone()),
                };
                return Err(PlatformError::AlreadyRunning { pid, endpoint });
            }
            state.core.next_guard += 1;
            let generation = state.core.next_guard;
            state.core.lock = Some((self.inst.id, generation));
            state.core.stop_requested.remove(&self.inst.id);
            state.core.record = Some(record.clone());
            generation
        };
        Ok(InstanceGuard::new(
            record,
            Box::new(Hold {
                world: self.inst.world.clone(),
                instance: self.inst.id,
                generation,
            }),
        ))
    }

    /// Ends the instance that holds the lock: its core process, its lock and its endpoints.
    fn end_holder(world: &World, instance: u64, forced: bool) {
        let mut state = world.lock();
        if let Some(pid) = state.cores.get(&instance).copied() {
            let status = if forced {
                state.signal_status(Signal::Kill)
            } else {
                state.exit_status(0)
            };
            state.end(pid, status);
        }
        if state
            .core
            .lock
            .is_some_and(|(holder, _)| holder == instance)
        {
            state.core.lock = None;
        }
        state.endpoints.retain(|_, e| e.instance != instance);
        state.core.auto_stop.remove(&instance);
        drop(state);
        world.notify();
    }

    /// Asks the live core to stop and waits up to `budget`: the instance that was asked and whether
    /// it let go of the lock; None when no core lives.
    fn ask_to_stop(&self, budget: Duration) -> Option<(u64, bool)> {
        let world = &self.inst.world;
        let record = self.live_record()?;
        let holder = {
            let mut state = world.lock();
            let (holder, _) = state.core.lock?;
            if state.cores.get(&holder) != Some(&record.process.pid) {
                return None;
            }
            state.core.stop_requested.insert(holder);
            if state.core.auto_stop.contains(&holder) {
                return Some((holder, true));
            }
            holder
        };
        world.notify();
        let guard = world.lock();
        let (state, released) = world.wait_until(guard, Some(Instant::now() + budget), |s| {
            s.core.lock.is_none_or(|(h, _)| h != holder)
        });
        drop(state);
        Some((holder, released))
    }

    fn start_simulated_core(&self) -> Result<u32, PlatformError> {
        let address = self.address()?;
        let (id, pid) = {
            let mut state = self.inst.world.lock();
            let id = state.next_id();
            let unit = state.new_unit(id, "core", false);
            let pid = state.new_proc(unit, None, None, None);
            state.set_root(unit, pid);
            state.cores.insert(id, pid);
            state.core.auto_stop.insert(id);
            state.core.next_guard += 1;
            let generation = state.core.next_guard;
            state.core.lock = Some((id, generation));
            state.core.record = Some(InstanceRecord {
                process: state.procs[&pid].identity.clone(),
                endpoint: address.clone(),
                core_version: crate::build_id().to_owned(),
                phase: InstancePhase::Serving,
                session: None,
                shutdown_ready: None,
            });
            (id, pid)
        };
        let (_, mut receiver) = super::ipc::register(&self.inst.world, id, &address, None);
        std::thread::Builder::new()
            .name(format!("fake-core-{pid}"))
            .spawn(move || {
                let mut held: Vec<PendingConn> = Vec::new();
                while let Some(conn) = receiver.blocking_recv() {
                    held.push(conn);
                }
            })
            .map_err(|e| PlatformError::io("start the simulated core", e))?;
        self.inst.world.notify();
        Ok(pid)
    }
}

struct Hold {
    world: Arc<World>,
    instance: u64,
    generation: u64,
}

impl InstanceHold for Hold {
    fn write_record(&self, record: &InstanceRecord) -> Result<(), PlatformError> {
        let mut state = self.world.lock();
        if state.core.lock != Some((self.instance, self.generation)) {
            return Err(PlatformError::Conflict {
                what: "instance record",
                reason: "this guard no longer holds the instance lock".into(),
            });
        }
        state.core.record = Some(record.clone());
        Ok(())
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self.world.lock();
        let held = state.core.lock == Some((self.instance, self.generation));
        if held {
            state.core.lock = None;
        }
        drop(state);
        if std::env::var_os("ADE_1108_CAUSES").is_some() {
            eprintln!(
                "ADE1108_CAUSES at={} event=fake.guard_drop instance={} guard_generation={} released={held}",
                chrono::Utc::now().timestamp_millis(),
                self.instance,
                self.generation
            );
        }
        self.world.notify();
    }
}

impl CoreLifetime for FakeLifetime {
    fn acquire_instance(&self) -> Result<InstanceGuard, PlatformError> {
        self.take_lock()
    }

    fn notify_ready(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn notify_stopping(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn stop_requested(&self) -> BoxFuture<'_, StopCause> {
        Box::pin(async move {
            loop {
                if self
                    .inst
                    .world
                    .lock()
                    .core
                    .stop_requested
                    .contains(&self.inst.id)
                {
                    return StopCause::StopRequest;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    }

    fn install(&self, core_exe: &Path) -> Result<Installed, PlatformError> {
        if !core_exe.is_absolute() {
            return Err(PlatformError::InvalidInput {
                what: "core executable",
                reason: "the path must be absolute".into(),
            });
        }
        self.inst.world.lock().core.installed = true;
        Ok(Installed::Yes)
    }

    fn uninstall(&self) -> Result<(), PlatformError> {
        let mut state = self.inst.world.lock();
        state.core.installed = false;
        state.core.autostart = false;
        Ok(())
    }

    fn start(&self, _wait: StartWait) -> Result<Started, PlatformError> {
        let world = &self.inst.world;
        let guard = world.lock();
        let (state, _) = world.wait_until(guard, Some(Instant::now() + START_BOUND), |s| {
            s.core.lock.is_none()
                || s.core
                    .record
                    .as_ref()
                    .is_some_and(|r| r.phase != InstancePhase::Starting)
        });
        let held = state.core.lock.is_some();
        drop(state);
        if held {
            if let Some(record) = self.live_record() {
                return Ok(Started::AlreadyRunning { record });
            }
            return Err(PlatformError::Timeout {
                what: "start: the lock holder did not bind",
                after: START_BOUND,
            });
        }
        let pid = self.start_simulated_core()?;
        Ok(Started::Detached { pid })
    }

    fn running(&self) -> Result<Option<InstanceRecord>, PlatformError> {
        Ok(self.live_record())
    }

    fn stop(&self, budget: Duration) -> Result<Stopped, PlatformError> {
        let Some((holder, released)) = self.ask_to_stop(budget) else {
            return Ok(Stopped::NotRunning);
        };
        if std::env::var_os("ADE_1108_CAUSES").is_some() {
            eprintln!(
                "ADE1108_CAUSES at={} event=fake.stop_result instance={holder} released={released}",
                chrono::Utc::now().timestamp_millis()
            );
        }
        Self::end_holder(&self.inst.world, holder, !released);
        Ok(if released {
            Stopped::Graceful
        } else {
            Stopped::Forced
        })
    }

    fn stop_in_order(&self, budget: Duration) -> Result<Stopped, PlatformError> {
        match self.ask_to_stop(budget) {
            None => Ok(Stopped::NotRunning),
            Some((holder, true)) => {
                Self::end_holder(&self.inst.world, holder, false);
                Ok(Stopped::Graceful)
            }
            Some((_, false)) => Err(PlatformError::Timeout {
                what: "wait for the core to stop",
                after: budget,
            }),
        }
    }

    fn stop_and_hold(&self, budget: Duration) -> Result<InstanceGuard, PlatformError> {
        self.stop(budget)?;
        let deadline = Instant::now() + START_BOUND;
        loop {
            match self.take_lock() {
                Ok(guard) => return Ok(guard),
                Err(PlatformError::AlreadyRunning { pid: Some(pid), .. }) => {
                    return Err(PlatformError::Conflict {
                        what: "instance lock",
                        reason: format!("another core (pid {pid}) took the lock first"),
                    });
                }
                Err(PlatformError::AlreadyRunning { .. }) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(PlatformError::AlreadyRunning { .. }) => {
                    return Err(PlatformError::Conflict {
                        what: "instance lock",
                        reason: "the lock was not released".into(),
                    });
                }
                Err(other) => return Err(other),
            }
        }
    }

    fn status(&self) -> Result<CoreStatus, PlatformError> {
        let record = self.live_record();
        let installed = if self.inst.world.lock().core.installed {
            Installed::Yes
        } else {
            Installed::No
        };
        Ok(CoreStatus {
            pid: record.as_ref().map(|r| r.process.pid),
            supervisor: if record.is_some() {
                Supervisor::Detached
            } else {
                Supervisor::None
            },
            installed,
        })
    }

    fn autostart(&self) -> Result<Autostart, PlatformError> {
        Ok(if self.inst.world.lock().core.autostart {
            Autostart::On
        } else {
            Autostart::Off
        })
    }

    fn set_autostart(
        &self,
        enabled: bool,
        if_running: IfCoreRunning,
    ) -> Result<Autostart, PlatformError> {
        if enabled {
            let mut state = self.inst.world.lock();
            if !state.core.installed {
                return Err(PlatformError::Conflict {
                    what: "autostart",
                    reason: "the core is not installed".into(),
                });
            }
            state.core.autostart = true;
            return Ok(Autostart::On);
        }
        let conflicts = self.inst.faults().autostart_off_conflicts_while_running;
        if conflicts && self.live_record().is_some() {
            match if_running {
                IfCoreRunning::Keep => {
                    return Err(PlatformError::AutostartWouldStopCore);
                }
                IfCoreRunning::StopFirst => {
                    self.stop(DEFAULT_STOP_BUDGET)?;
                }
            }
        }
        self.inst.world.lock().core.autostart = false;
        Ok(Autostart::Off)
    }
}
