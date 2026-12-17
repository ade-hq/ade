use std::path::Path;

use crate::api::machine::UnsupportedMachineLoad;
use crate::{
    BootId, DiskSpace, MachineCounters, MachineLoadSource, PlatformError, ProcessSample,
    ProcessTicks, RecordedTree,
};

pub(super) struct MacMachineLoad;

impl MachineLoadSource for MacMachineLoad {
    fn read(&self, root: &Path) -> Result<MachineCounters, PlatformError> {
        UnsupportedMachineLoad.read(root)
    }

    fn read_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        UnsupportedMachineLoad.read_processes(boot, trees, previous)
    }

    fn disk_space(&self, path: &Path) -> Result<DiskSpace, PlatformError> {
        crate::unix::machine::disk_space(path)
            .map_err(|error| PlatformError::io("read the volume's free space", error))
    }
}
