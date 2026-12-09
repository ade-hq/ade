use std::ffi::CString;
use std::fs;
use std::io;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::{CpuCounters, MachineCounters, MachineLoadSource, PlatformError};

pub(super) struct LinuxMachineLoad;

impl MachineLoadSource for LinuxMachineLoad {
    fn read(&self, projects_root: &Path) -> Result<MachineCounters, PlatformError> {
        let stat = proc_file("/proc/stat")?;
        let meminfo = proc_file("/proc/meminfo")?;
        let load = proc_file("/proc/loadavg")?;
        let (disk_available_bytes, disk_total_bytes) = disk_space(projects_root)
            .map_err(|cause| PlatformError::io("read projects filesystem space", cause))?;
        let (cpu, ram_used_bytes, ram_total_bytes, load_1m_hundredths) =
            parse_proc(&stat, &meminfo, &load).ok_or_else(|| {
                PlatformError::io("read machine counters", io::ErrorKind::InvalidData.into())
            })?;
        Ok(MachineCounters {
            cpu,
            ram_used_bytes,
            ram_total_bytes,
            disk_available_bytes,
            disk_total_bytes,
            load_1m_hundredths,
        })
    }
}

fn proc_file(path: &'static str) -> Result<String, PlatformError> {
    fs::read_to_string(path).map_err(|cause| PlatformError::io(path, cause))
}

fn parse_proc(stat: &str, meminfo: &str, load: &str) -> Option<(CpuCounters, u64, u64, u32)> {
    let mut fields = stat.lines().next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    // guest and guest_nice are already accounted for in user and nice.
    let mut ticks = [0_u64; 8];
    for tick in &mut ticks {
        *tick = fields.next()?.parse().ok()?;
    }
    let total = ticks.iter().copied().try_fold(0_u64, u64::checked_add)?;
    let idle = ticks[3].checked_add(ticks[4])?;
    let cpu = CpuCounters { total, idle };

    let memory = |field| {
        let mut values = meminfo
            .lines()
            .find_map(|line| line.strip_prefix(field))?
            .split_whitespace();
        let kib = values.next()?.parse::<u64>().ok()?;
        (values.next()? == "kB").then_some(kib)?.checked_mul(1024)
    };
    let ram_total = memory("MemTotal:")?;
    let ram_used = ram_total.checked_sub(memory("MemAvailable:")?)?;
    let (whole, fraction) = load.split_whitespace().next()?.split_once('.')?;
    if fraction.len() != 2 {
        return None;
    }
    let load = whole
        .parse::<u32>()
        .ok()?
        .checked_mul(100)?
        .checked_add(fraction.parse().ok()?)?;
    Some((cpu, ram_used, ram_total, load))
}

fn disk_space(path: &Path) -> io::Result<(u64, u64)> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL terminated and stat points to writable storage of the required size.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: statvfs successfully initialized the structure.
    let stat = unsafe { stat.assume_init() };
    let bytes = |blocks| {
        u64::try_from(u128::from(stat.f_frsize) * u128::from(blocks))
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
    };
    Ok((bytes(stat.f_bavail)?, bytes(stat.f_blocks)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_counters_use_available_memory_and_cpu_deltas() {
        let meminfo = "MemTotal: 16000 kB\nMemFree: 250 kB\nMemAvailable: 6000 kB\n";
        let load = "1.07 2.00 3.00 1/500 999";
        let (previous, used, total, load_1m) =
            parse_proc("cpu  100 10 20 800 20 10 10 30 40 5\ncpu0 0", meminfo, load).unwrap();
        let (next, ..) = parse_proc("cpu  115 10 25 865 25 10 20 30 55 5", meminfo, load).unwrap();

        assert_eq!(next.percent_since(&previous), Some(30));
        assert_eq!((used, total, load_1m), (10_240_000, 16_384_000, 107));
        assert_eq!(next.percent_since(&next), None);
        assert!(parse_proc("cpu 0", meminfo, load).is_none());
    }
}
