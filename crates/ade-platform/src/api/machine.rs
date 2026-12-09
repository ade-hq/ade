use std::path::Path;

use crate::PlatformError;

pub trait MachineLoadSource: Send + Sync {
    fn read(&self, projects_root: &Path) -> Result<MachineCounters, PlatformError>;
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
}
