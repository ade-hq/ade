use std::{collections::HashMap, path::Path};

use crate::{BootId, PlatformError, RecordedTree};

pub trait MachineLoadSource: Send + Sync {
    fn read(&self, projects_root: &Path) -> Result<MachineCounters, PlatformError>;
    fn read_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError>;
    /// A machine view may opt selected project trees into proportional accounting.
    /// Platforms without a proportional reading keep their existing resident counters.
    fn read_project_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        _project_trees: &[bool],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        self.read_processes(boot, trees, previous)
    }

    /// Free and total bytes of the file system holding `path`, for space checks before a large
    /// write. The default takes them from `read`. macOS and Windows answer this alone
    /// while their other counters are `Unsupported`.
    fn disk_space(&self, path: &Path) -> Result<DiskSpace, PlatformError> {
        self.read(path).map(|counters| DiskSpace {
            available_bytes: counters.disk_available_bytes,
            total_bytes: counters.disk_total_bytes,
        })
    }
}

/// Bytes the caller may still write on a file system (after quotas), and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSpace {
    pub available_bytes: u64,
    pub total_bytes: u64,
}

/// Cumulative CPU ticks keyed by PID and start time for two-sample deltas.
pub type ProcessTicks = HashMap<(u32, u64), u64>;

pub struct ProcessSample {
    pub ticks: ProcessTicks,
    /// One row for each input tree, in input order.
    pub trees: Vec<ProcessCounters>,
    pub adehq: ProcessCounters,
    pub other: ProcessCounters,
    pub project_memory: ProjectMemorySample,
}

/// The RAM estimate used only by the machine-wide breakdown.
pub enum ProjectMemorySample {
    /// The platform has no proportional measurement.
    Resident,
    /// Linux could not complete the project PSS sample.
    Unavailable,
    /// One estimate in bytes per input tree. Unselected trees contribute zero.
    Proportional(Vec<u64>),
}

#[derive(Default)]
pub struct ProcessCounters {
    pub cpu_ticks: u64,
    pub rss_bytes: u64,
    pub count: usize,
}

impl std::ops::AddAssign for ProcessCounters {
    fn add_assign(&mut self, rhs: Self) {
        self.cpu_ticks = self.cpu_ticks.saturating_add(rhs.cpu_ticks);
        self.rss_bytes = self.rss_bytes.saturating_add(rhs.rss_bytes);
        self.count += rhs.count;
    }
}

pub struct MachineCounters {
    pub cpu: CpuCounters,
    pub ram_used_bytes: u64,
    pub ram_total_bytes: u64,
    pub disk_available_bytes: u64,
    pub disk_total_bytes: u64,
    pub load_1m_hundredths: u32,
}

pub struct CpuCounters {
    pub total: u64,
    pub idle: u64,
}

impl CpuCounters {
    pub fn percent_since(&self, previous: &Self) -> Option<u8> {
        let total = self.total.checked_sub(previous.total)?;
        let idle = self.idle.checked_sub(previous.idle)?;
        let busy = total.checked_sub(idle)?;
        (total != 0).then(|| ((u128::from(busy) * 100) / u128::from(total)) as u8)
    }
}

pub(crate) struct UnsupportedMachineLoad;

impl MachineLoadSource for UnsupportedMachineLoad {
    fn read(&self, _: &Path) -> Result<MachineCounters, PlatformError> {
        Err(PlatformError::unsupported("machine load"))
    }

    fn read_processes(
        &self,
        _: &BootId,
        _: &[RecordedTree],
        _: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        Err(PlatformError::unsupported("process load"))
    }
}
