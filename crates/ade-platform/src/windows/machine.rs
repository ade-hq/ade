//! Windows machine counters. Only the free space of a volume is read so far, for the package
//! store's space check (ADE-276); CPU, memory and process load stay `Unsupported`, which the
//! `machine` topic reports as such (core-ipc.md).

use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

use super::win::{check, wide_path};
use crate::{
    BootId, DiskSpace, MachineCounters, MachineLoadSource, PlatformError, ProcessSample,
    ProcessTicks, RecordedTree,
};

pub(super) struct WinMachineLoad;

impl MachineLoadSource for WinMachineLoad {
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

    /// `GetDiskFreeSpaceExW` on an existing directory: the bytes available to this user, which
    /// a disk quota can make smaller than the volume's free bytes.
    fn disk_space(&self, path: &Path) -> Result<DiskSpace, PlatformError> {
        let name = wide_path(path);
        let mut available = 0u64;
        let mut total = 0u64;
        // SAFETY: a NUL-terminated path and two outputs; the third is optional.
        check(unsafe {
            GetDiskFreeSpaceExW(
                name.as_ptr(),
                &mut available,
                &mut total,
                std::ptr::null_mut(),
            )
        })
        .map_err(|e| PlatformError::io("read the volume's free space", e))?;
        Ok(DiskSpace {
            available_bytes: available,
            total_bytes: total,
        })
    }
}
