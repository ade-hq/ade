use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::FileTypeExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::portable::names::DESKTOP_EXE;
use crate::unix::machine::disk_space;
use crate::{
    BootId, CardDriver, CardMemory, Containment, CpuCounters, GpuBackend, GpuDevice, GpuMemory,
    InferenceMemory, MachineCounters, MachineLoadSource, PlatformError, ProcessCounters,
    ProcessSample, ProcessTicks, ProjectMemorySample, RecordedTree, RocmHost,
};

use super::{
    cgroup::{self, Cgroup},
    process::{Children, ProcStat, proc_snapshot_at, session_members},
};

pub(super) struct LinuxMachineLoad;

impl MachineLoadSource for LinuxMachineLoad {
    fn read(&self, projects_root: &Path) -> Result<MachineCounters, PlatformError> {
        let stat = proc_file("/proc/stat")?;
        let meminfo = proc_file("/proc/meminfo")?;
        let load = proc_file("/proc/loadavg")?;
        let disk = disk_space(projects_root)
            .map_err(|cause| PlatformError::io("read projects filesystem space", cause))?;
        let (cpu, ram_used_bytes, ram_total_bytes, load_1m_hundredths) =
            parse_proc(&stat, &meminfo, &load).ok_or_else(|| {
                PlatformError::io("read machine counters", io::ErrorKind::InvalidData.into())
            })?;
        Ok(MachineCounters {
            cpu,
            ram_used_bytes,
            ram_total_bytes,
            disk_available_bytes: disk.available_bytes,
            disk_total_bytes: disk.total_bytes,
            load_1m_hundredths,
        })
    }

    fn read_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        read_platform_processes(boot, trees, previous, None)
    }

    fn read_project_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        project_trees: &[bool],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        read_platform_processes(boot, trees, previous, Some(project_trees))
    }
}

fn read_platform_processes(
    boot: &BootId,
    trees: &[RecordedTree],
    previous: Option<&ProcessTicks>,
    project_trees: Option<&[bool]>,
) -> Result<ProcessSample, PlatformError> {
    // SAFETY: sysconf takes a constant and does not access caller memory.
    let page_bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let page_bytes = u64::try_from(page_bytes)
        .map_err(|_| PlatformError::io("read process page size", io::Error::last_os_error()))?;
    let desktop_exe = crate::own_exe()
        .ok()
        .map(|core| core.with_file_name(DESKTOP_EXE));
    let source = ProcSource {
        proc_root: Path::new("/proc"),
        cgroup_path: &Cgroup::path_for_record,
    };
    sample_with_projects(
        &source,
        boot,
        trees,
        previous,
        SampleOptions {
            page_bytes,
            core_pid: std::process::id(),
            desktop_exe: desktop_exe.as_deref(),
            project_trees,
        },
    )
}

/// Where a process sample reads: `proc_root` for process files, and `cgroup_path` to turn a
/// recorded cgroup into a directory. Tests point both at fixtures.
struct ProcSource<'a> {
    proc_root: &'a Path,
    cgroup_path: &'a dyn Fn(&str) -> Option<PathBuf>,
}

#[cfg(test)]
fn read_processes(
    proc_root: &Path,
    boot: &BootId,
    trees: &[RecordedTree],
    previous: Option<&ProcessTicks>,
    page_bytes: u64,
    core_pid: u32,
    desktop_exe: Option<&Path>,
) -> Result<ProcessSample, PlatformError> {
    let source = ProcSource {
        proc_root,
        cgroup_path: &Cgroup::path_for_record,
    };
    sample_processes(
        &source,
        boot,
        trees,
        previous,
        page_bytes,
        core_pid,
        desktop_exe,
    )
}

#[cfg(test)]
fn sample_processes(
    source: &ProcSource<'_>,
    boot: &BootId,
    trees: &[RecordedTree],
    previous: Option<&ProcessTicks>,
    page_bytes: u64,
    core_pid: u32,
    desktop_exe: Option<&Path>,
) -> Result<ProcessSample, PlatformError> {
    sample_with_projects(
        source,
        boot,
        trees,
        previous,
        SampleOptions {
            page_bytes,
            core_pid,
            desktop_exe,
            project_trees: None,
        },
    )
}

struct SampleOptions<'a> {
    page_bytes: u64,
    core_pid: u32,
    desktop_exe: Option<&'a Path>,
    project_trees: Option<&'a [bool]>,
}

fn sample_with_projects(
    source: &ProcSource<'_>,
    boot: &BootId,
    trees: &[RecordedTree],
    previous: Option<&ProcessTicks>,
    options: SampleOptions<'_>,
) -> Result<ProcessSample, PlatformError> {
    let proc_root = source.proc_root;
    let deadline = Instant::now() + Duration::from_secs(2);
    let selected = options
        .project_trees
        .filter(|flags| flags.len() == trees.len());
    let is_project = |index| selected.is_some_and(|flags| flags[index]);
    let mut project_members_complete = true;
    let (stats, complete) = proc_snapshot_at(proc_root, deadline);
    if !complete {
        return Err(incomplete_snapshot());
    }
    let mut recorded = HashMap::new();
    let exact_for = |tree: &RecordedTree| -> HashSet<u32> {
        std::iter::once(&tree.root)
            .chain(&tree.members)
            .filter(|identity| {
                identity.boot == boot.as_str()
                    && stats.get(&identity.pid).is_some_and(|stat| {
                        stat.alive && identity.started.parse() == Ok(stat.start)
                    })
            })
            .map(|identity| identity.pid)
            .collect()
    };
    let exact: Vec<_> = trees.iter().map(exact_for).collect();
    // Recorded identities take precedence over inferred membership. A process can
    // contribute to only one terminal even if records overlap.
    for (index, exact) in exact.iter().enumerate() {
        for pid in exact {
            recorded.entry(*pid).or_insert(index);
        }
    }
    // One parent-to-children map serves every session tree of this snapshot (ADE-41).
    let children = Children::of(&stats);
    let mut owners = recorded.clone();
    for (index, (tree, mut exact)) in trees.iter().zip(exact).enumerate() {
        if Instant::now() >= deadline {
            return Err(incomplete_snapshot());
        }
        if tree.root.boot != boot.as_str() {
            continue;
        }
        let Ok(start) = tree.root.started.parse::<u64>() else {
            continue;
        };
        exact.retain(|pid| recorded.get(pid) == Some(&index));
        match &tree.containment {
            Containment::Session { sid, .. }
                if !exact.is_empty() && stats.get(sid).is_none_or(|stat| stat.start == start) =>
            {
                for stat in session_members(&stats, &children, *sid, start, exact, |pid| {
                    recorded.get(&pid).is_none_or(|owner| *owner == index)
                }) {
                    owners.entry(stat.pid).or_insert(index);
                }
            }
            Containment::Cgroup { path } => {
                // A member's stat comes from the snapshot, not from a second read (ADE-41). The
                // pid list is read after the snapshot, so a listed pid names the process the
                // snapshot saw unless that process exited and its pid came back within this sample.
                // Linux hands out pids in a cycle, so that takes a full wrap, and the start bound
                // still rejects any process older than the tree's root.
                if let Some(path) = (source.cgroup_path)(path) {
                    let (pids, complete) = cgroup::pids(&path, deadline);
                    if is_project(index) && !complete && !matches!(path.try_exists(), Ok(false)) {
                        project_members_complete = false;
                    }
                    for pid in pids {
                        if stats.get(&pid).is_some_and(|stat| stat.start >= start) {
                            owners.entry(pid).or_insert(index);
                        } else if is_project(index) && !stats.contains_key(&pid) {
                            project_members_complete = false;
                        }
                    }
                } else if is_project(index) {
                    project_members_complete = false;
                }
            }
            _ => {}
        }
    }
    if Instant::now() >= deadline {
        return Err(incomplete_snapshot());
    }

    let mut sample = ProcessSample {
        ticks: ProcessTicks::with_capacity(stats.len()),
        trees: trees.iter().map(|_| ProcessCounters::default()).collect(),
        adehq: ProcessCounters::default(),
        other: ProcessCounters::default(),
        project_memory: ProjectMemorySample::Unavailable,
    };
    let mut project_processes = Vec::new();
    for stat in stats.into_values().filter(|stat| stat.alive) {
        let key = (stat.pid, stat.start);
        let cpu_ticks = previous
            .and_then(|before| before.get(&key))
            .map_or(0, |before| stat.cpu_ticks.saturating_sub(*before));
        sample.ticks.insert(key, stat.cpu_ticks);
        let load = if stat.pid == options.core_pid
            || options
                .desktop_exe
                .is_some_and(|exe| is_desktop(proc_root, &stat, exe))
        {
            &mut sample.adehq
        } else if let Some(&index) = owners.get(&stat.pid) {
            if is_project(index) {
                project_processes.push((index, stat.pid, stat.start));
            }
            &mut sample.trees[index]
        } else {
            &mut sample.other
        };
        *load += ProcessCounters {
            cpu_ticks,
            rss_bytes: stat.rss_pages.saturating_mul(options.page_bytes),
            count: 1,
        };
    }
    if selected.is_some()
        && project_members_complete
        && let Some(bytes) = project_pss(proc_root, &project_processes, trees.len(), deadline)
    {
        sample.project_memory = ProjectMemorySample::Proportional(bytes);
    }
    Ok(sample)
}

fn project_pss(
    proc_root: &Path,
    processes: &[(usize, u32, u64)],
    trees: usize,
    deadline: Instant,
) -> Option<Vec<u64>> {
    let mut estimates = vec![0_u64; trees];
    for &(index, pid, start) in processes {
        let identity_matches = || {
            ProcStat::read_at(proc_root, pid)
                .is_ok_and(|current| current.alive && current.start == start)
        };
        if Instant::now() >= deadline || !identity_matches() {
            return None;
        }
        let rollup =
            fs::read_to_string(proc_root.join(pid.to_string()).join("smaps_rollup")).ok()?;
        let bytes = memory_bytes(&rollup, "Pss_Anon:")?
            .checked_add(memory_bytes(&rollup, "Pss_Shmem:")?)?;
        if Instant::now() >= deadline || !identity_matches() {
            return None;
        }
        estimates[index] = estimates[index].checked_add(bytes)?;
    }
    (Instant::now() < deadline).then_some(estimates)
}

fn is_desktop(proc_root: &Path, stat: &ProcStat, desktop_exe: &Path) -> bool {
    stat.desktop_candidate
        && fs::read_link(proc_root.join(stat.pid.to_string()).join("exe"))
            .is_ok_and(|exe| exe == desktop_exe)
        && ProcStat::read_at(proc_root, stat.pid)
            .is_ok_and(|current| current.alive && current.start == stat.start)
}

fn incomplete_snapshot() -> PlatformError {
    PlatformError::io(
        "read process load",
        io::Error::other("incomplete process snapshot"),
    )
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

    let ram_total = memory_bytes(meminfo, "MemTotal:")?;
    let ram_used = ram_total.checked_sub(memory_bytes(meminfo, "MemAvailable:")?)?;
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

fn memory_bytes(meminfo: &str, field: &str) -> Option<u64> {
    let mut values = meminfo
        .lines()
        .find_map(|line| line.strip_prefix(field))?
        .split_whitespace();
    let kib = values.next()?.parse::<u64>().ok()?;
    (values.next()? == "kB").then_some(kib)?.checked_mul(1024)
}

pub(crate) async fn inference_memory() -> InferenceMemory {
    let ram_available_bytes = proc_file("/proc/meminfo")
        .ok()
        .and_then(|contents| memory_bytes(&contents, "MemAvailable:"));
    let gpus = fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let index = name.to_str()?.strip_prefix("card")?;
            // Connector entries (card0-DP-1, etc.) are not separate GPUs.
            index.parse::<u32>().ok()?;
            amdgpu_memory(&entry.path().join("device"))
        })
        .chain(nvidia_memory().await)
        .collect();
    InferenceMemory {
        ram_available_bytes,
        gpus,
    }
}

fn amdgpu_memory(device: &Path) -> Option<GpuMemory> {
    let read = |field| {
        fs::read_to_string(device.join(field))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    let total = read("mem_info_vram_total")?;
    let used = read("mem_info_vram_used")?;
    (total > 0).then_some(GpuMemory {
        total_bytes: total,
        available_bytes: total.saturating_sub(used),
    })
}

pub(crate) async fn card_memory() -> Vec<CardMemory> {
    let mut cards = amd_cards(Path::new("/sys/class/drm"));
    if let Some(readings) = nvidia_readings("pci.bus_id,memory.total,memory.free").await {
        // A query of its own: a driver that refuses the display field still reports the memory.
        let displays = nvidia_readings("pci.bus_id,display_active").await;
        cards.extend(nvidia_cards(&readings, displays.as_deref()));
    }
    cards
}

fn uses_amdgpu(device: &Path) -> bool {
    fs::read_link(device.join("driver"))
        .is_ok_and(|driver| driver.file_name().is_some_and(|name| name == "amdgpu"))
}

/// The cards of the amdgpu driver below `drm`, which is `/sys/class/drm`.
fn amd_cards(drm: &Path) -> Vec<CardMemory> {
    fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let card = name.to_str()?;
            // Connector entries (card0-DP-1, etc.) are not separate GPUs.
            card.strip_prefix("card")?.parse::<u32>().ok()?;
            let device = entry.path().join("device");
            if !uses_amdgpu(&device) {
                return None;
            }
            let address = fs::canonicalize(&device).ok()?;
            Some(CardMemory {
                id: pci_id(address.file_name()?.to_str()?)?,
                driver: CardDriver::Amdgpu,
                memory: amdgpu_memory(&device),
                may_have_screen: may_have_screen(drm, card, &device),
            })
        })
        .collect()
}

/// Whether a monitor is connected to the card, or the kernel cannot tell. A monitor that is asleep
/// or off can drop its link and then reads as disconnected, so the boot card counts as one with a
/// screen as soon as it has a connector (local-engines.md 5.1).
fn may_have_screen(drm: &Path, card: &str, device: &Path) -> bool {
    let Ok(entries) = fs::read_dir(drm) else {
        return true;
    };
    let mut connectors = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        let name = entry.file_name();
        let Some(connector) = name
            .to_str()
            .and_then(|name| name.strip_prefix(card)?.strip_prefix('-'))
        else {
            continue;
        };
        // The card's own capture output, not a monitor.
        if connector.starts_with("Writeback-") {
            continue;
        }
        connectors = true;
        let disconnected = fs::read_to_string(entry.path().join("status"))
            .is_ok_and(|status| status.trim() == "disconnected");
        if !disconnected {
            return true;
        }
    }
    connectors
        && match fs::read_to_string(device.join("boot_vga")) {
            Ok(boot) => boot.trim() != "0",
            // The kernel shows the attribute on VGA devices only.
            Err(cause) => cause.kind() != io::ErrorKind::NotFound,
        }
}

/// The cards of nvidia-smi's CSV lines: `readings` holds the address, total and free MiB of each,
/// `displays` the address and whether a display is initialized on it, also without a monitor.
fn nvidia_cards(readings: &str, displays: Option<&str>) -> Vec<CardMemory> {
    let without_screen: HashSet<String> = displays
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (address, display) = line.split_once(',')?;
            if display.trim() != "Disabled" {
                return None;
            }
            pci_id(address)
        })
        .collect();
    readings
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(',');
            let id = pci_id(fields.next()?)?;
            Some(CardMemory {
                driver: CardDriver::Nvidia,
                memory: nvidia_card_memory(fields.next()?, fields.next()?),
                may_have_screen: !without_screen.contains(&id),
                id,
            })
        })
        .collect()
}

/// The device id of local-engines.md 2.2 from the kernel's address, `0000:03:00.0`, or
/// nvidia-smi's, `00000000:03:00.0`.
fn pci_id(address: &str) -> Option<String> {
    let mut parts = address.trim().split([':', '.']);
    let mut number = || u32::from_str_radix(parts.next()?, 16).ok();
    let (domain, bus, device, function) = (number()?, number()?, number()?, number()?);
    parts
        .next()
        .is_none()
        .then(|| format!("pci:{domain:04x}:{bus:02x}:{device:02x}.{function:x}"))
}

async fn nvidia_memory() -> Vec<GpuMemory> {
    let Some(readings) = nvidia_readings("memory.total,memory.free").await else {
        return Vec::new();
    };
    readings
        .lines()
        .filter_map(|line| {
            let (total, free) = line.split_once(',')?;
            nvidia_card_memory(total, free)
        })
        .collect()
}

fn nvidia_card_memory(total: &str, free: &str) -> Option<GpuMemory> {
    let mib = |value: &str| value.trim().parse::<u64>().ok()?.checked_mul(1024 * 1024);
    let total_bytes = mib(total)?;
    (total_bytes > 0).then_some(GpuMemory {
        total_bytes,
        available_bytes: mib(free)?,
    })
}

/// One CSV line for each card with the `fields` of `nvidia-smi --query-gpu`.
async fn nvidia_readings(fields: &str) -> Option<String> {
    let output = tokio::time::timeout(
        Duration::from_secs(1),
        tokio::process::Command::new("/usr/bin/nvidia-smi")
            .arg(format!("--query-gpu={fields}"))
            .arg("--format=csv,noheader,nounits")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()
}

/// The GPUs of this machine for the device list (local-engines.md 2.2, ADE-26).
pub(crate) async fn gpu_devices() -> Vec<GpuDevice> {
    let nvidia = nvidia_readings("pci.bus_id,name,memory.total,memory.free").await;
    drm_devices(
        Path::new("/sys/class/drm"),
        nvidia.as_deref().unwrap_or_default(),
    )
}

/// The cards below `drm`, which is `/sys/class/drm`, with the system memory of `/proc/meminfo`
/// for the processor's own graphics.
fn drm_devices(drm: &Path, nvidia: &str) -> Vec<GpuDevice> {
    let ram = proc_file("/proc/meminfo")
        .map(|meminfo| SystemMemory::read(&meminfo))
        .unwrap_or_default();
    devices_sharing(drm, nvidia, ram, &amdgpu_fusion)
}

/// What `/proc/meminfo` says of the system memory a GPU of the processor shares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SystemMemory {
    total_bytes: Option<u64>,
    available_bytes: Option<u64>,
}

impl SystemMemory {
    fn read(meminfo: &str) -> Self {
        Self {
            total_bytes: memory_bytes(meminfo, "MemTotal:"),
            available_bytes: memory_bytes(meminfo, "MemAvailable:"),
        }
    }
}

/// The cards below `drm` in the order of their index, then the NVIDIA cards that only
/// `nvidia-smi` lists; `nvidia` holds its CSV lines of address, name, total and free MiB, and
/// `ram` the system memory the processor's own graphics shares; `fusion` asks the amdgpu driver
/// through a render node whether its card is the GPU of an APU. The id is the one `card_memory`
/// gives the same card. A card of a driver no engine runs on is left out, and so is one removed
/// while it is read.
fn devices_sharing(
    drm: &Path,
    nvidia: &str,
    ram: SystemMemory,
    fusion: &dyn Fn(&Path) -> Option<bool>,
) -> Vec<GpuDevice> {
    let mut nvidia: Vec<GpuDevice> = nvidia.lines().filter_map(nvidia_device).collect();
    let mut cards: Vec<(u32, PathBuf)> = fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            // Connector entries (card0-DP-1, etc.) are not separate GPUs.
            let index = name.to_str()?.strip_prefix("card")?.parse::<u32>().ok()?;
            Some((index, entry.path().join("device")))
        })
        .collect();
    cards.sort_unstable_by_key(|(index, _)| *index);
    let mut devices: Vec<GpuDevice> = Vec::new();
    for (_, device) in cards {
        let Some(card) = drm_device(&device, &mut nvidia, ram, fusion) else {
            continue;
        };
        if !devices.iter().any(|known| known.id == card.id) {
            devices.push(card);
        }
    }
    nvidia.retain(|reading| !devices.iter().any(|known| known.id == reading.id));
    devices.extend(nvidia);
    devices
}

/// One card of `drm` by its driver. An NVIDIA card takes the `nvidia-smi` reading of its address
/// out of `nvidia`, or lists without memory when the tool gave none. The processor's own graphics
/// is `unified` and sized by the system memory it may use (local-engines.md 2.2, ADE-26).
fn drm_device(
    device: &Path,
    nvidia: &mut Vec<GpuDevice>,
    ram: SystemMemory,
    fusion: &dyn Fn(&Path) -> Option<bool>,
) -> Option<GpuDevice> {
    let address = fs::canonicalize(device).ok()?;
    let id = pci_id(address.file_name()?.to_str()?)?;
    let driver = fs::read_link(device.join("driver")).ok()?;
    let card = match driver.file_name()?.to_str()? {
        "amdgpu" => {
            let unified = amdgpu_apu(device, fusion);
            let (total_bytes, available_bytes) = if unified {
                apu_memory(device, ram.available_bytes)
            } else {
                let memory = amdgpu_memory(device);
                (
                    memory.map(|memory| memory.total_bytes),
                    memory.map(|memory| memory.available_bytes),
                )
            };
            GpuDevice {
                backends: vec![GpuBackend::Rocm, GpuBackend::Hip, GpuBackend::Vulkan],
                name: card_name(device, "AMD"),
                total_bytes,
                available_bytes,
                unified,
                id,
            }
        }
        "nvidia" => match nvidia.iter().position(|reading| reading.id == id) {
            Some(position) => nvidia.remove(position),
            None => GpuDevice {
                backends: vec![GpuBackend::Cuda13, GpuBackend::Vulkan],
                name: card_name(device, "NVIDIA"),
                total_bytes: None,
                available_bytes: None,
                unified: false,
                id,
            },
        },
        // Intel's two kernel drivers; the kernel gives no memory reading for either.
        kernel_driver @ ("i915" | "xe") => {
            let unified = id == INTEL_INTEGRATED;
            let (total_bytes, available_bytes) = if unified {
                intel_memory(kernel_driver, ram)
            } else {
                (None, None)
            };
            GpuDevice {
                backends: vec![GpuBackend::Vulkan],
                name: card_name(device, "Intel"),
                total_bytes,
                available_bytes,
                unified,
                id,
            }
        }
        _ => return None,
    };
    Some(card)
}

/// Intel places the processor's own graphics at bus 0, device 2, function 0 [qemu-igd]; an Arc
/// card sits behind a PCIe port on another bus.
const INTEL_INTEGRATED: &str = "pci:0000:00:02.0";

/// What the processor's own Intel graphics may use: the heap of system memory Mesa's Vulkan
/// driver ANV offers it [mesa-anv], three quarters of the memory the kernel driver reports, or half
/// when that is 4 GiB or less. `i915` reports all of RAM. `xe` reported half of it before the kernel
/// raised its limit, and ANV takes that half as it is, so for `xe` the heap is half of RAM, the
/// lower of the two. Free is what ANV's budget offers on top of what is in use: the free RAM,
/// at most the heap, and nine tenths of that. Unknown RAM is no reading.
fn intel_memory(kernel_driver: &str, ram: SystemMemory) -> (Option<u64>, Option<u64>) {
    /// ANV's limit for the half heap.
    const SMALL_RAM: u64 = 4 << 30;
    let Some(ram_total) = ram.total_bytes else {
        return (None, None);
    };
    let heap = if kernel_driver == "xe" || ram_total <= SMALL_RAM {
        ram_total / 2
    } else {
        ram_total / 4 * 3
    };
    let available = ram.available_bytes.map(|free| free.min(heap) / 10 * 9);
    (Some(heap), available)
}

/// Whether an amdgpu card is the GPU of an APU, the processor's own graphics: the driver's
/// `AMDGPU_IDS_FLAGS_FUSION` through the card's render node [amdgpu-info]. A card asleep at run
/// time is not woken to ask, since opening its node powers it up; it counts as discrete, as the GPU
/// of an APU shares the processor's power and is not cut off on its own. A card whose node this
/// user may not open counts as discrete too.
fn amdgpu_apu(device: &Path, fusion: &dyn Fn(&Path) -> Option<bool>) -> bool {
    let asleep = fs::read_to_string(device.join("power/runtime_status"))
        .is_ok_and(|status| status.trim() == "suspended");
    !asleep && render_node(device).and_then(|node| fusion(&node)) == Some(true)
}

/// The render node of a card, `/dev/dri/renderD<minor>`, as its `drm` folder names it.
fn render_node(device: &Path) -> Option<PathBuf> {
    fs::read_dir(device.join("drm"))
        .ok()?
        .flatten()
        .find_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            name.strip_prefix("renderD")?.parse::<u32>().ok()?;
            Some(Path::new("/dev/dri").join(name))
        })
}

/// `DRM_IOCTL_AMDGPU_INFO`, `_IOW('d', 0x40 + 0x05, struct drm_amdgpu_info)` of a 32-byte request
/// [amdgpu-info].
const AMDGPU_INFO: u32 = 0x4020_6445;
/// The `AMDGPU_INFO_DEV_INFO` query, which returns `struct drm_amdgpu_info_device`.
const AMDGPU_INFO_DEV_INFO: u32 = 0x16;
/// The byte offset of `ids_flags` in `struct drm_amdgpu_info_device`.
const IDS_FLAGS_OFFSET: usize = 136;
/// `AMDGPU_IDS_FLAGS_FUSION`: the GPU is part of an APU.
const AMDGPU_IDS_FLAGS_FUSION: u64 = 0x1;

/// `struct drm_amdgpu_info` with the union of its query arguments, unused by this query, as words.
#[repr(C)]
struct AmdgpuInfoRequest {
    return_pointer: u64,
    return_size: u32,
    query: u32,
    arguments: [u32; 4],
}

/// The fusion flag the driver reports through `node`, or `None` when the node cannot be opened or
/// the driver refuses the query.
fn amdgpu_fusion(node: &Path) -> Option<bool> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(node)
        .ok()?;
    let mut info = [0u8; IDS_FLAGS_OFFSET + 8];
    let mut request = AmdgpuInfoRequest {
        return_pointer: info.as_mut_ptr() as u64,
        return_size: info.len() as u32,
        query: AMDGPU_INFO_DEV_INFO,
        arguments: [0; 4],
    };
    // SAFETY: the descriptor is open for the call, and the request matches the 32-byte layout the
    // ioctl number names; the driver writes at most `return_size` bytes to `info`, which lives
    // until the call returns.
    let status = unsafe {
        libc::ioctl(
            std::os::fd::AsRawFd::as_raw_fd(&file),
            AMDGPU_INFO as _,
            &mut request,
        )
    };
    if status != 0 {
        return None;
    }
    fusion_flag(&info)
}

/// The fusion flag of the bytes of `struct drm_amdgpu_info_device`.
fn fusion_flag(device_info: &[u8]) -> Option<bool> {
    let flags = device_info.get(IDS_FLAGS_OFFSET..IDS_FLAGS_OFFSET + 8)?;
    let flags = u64::from_ne_bytes(flags.try_into().ok()?);
    Some(flags & AMDGPU_IDS_FLAGS_FUSION != 0)
}

/// The memory the GPU of an APU may use: its carve-out of VRAM and the GTT, the system memory the
/// driver maps for it [amdgpu-memory]. Free GTT is free system memory, so it counts only as far as
/// `ram_available` reaches, and an unknown reading of either leaves the free memory unknown.
/// Without a GTT reading only the carve-out counts.
fn apu_memory(device: &Path, ram_available: Option<u64>) -> (Option<u64>, Option<u64>) {
    let read = |field: &str| {
        fs::read_to_string(device.join(field))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    let carve_out = amdgpu_memory(device);
    let Some(gtt_total) = read("mem_info_gtt_total").filter(|bytes| *bytes > 0) else {
        return (
            carve_out.map(|memory| memory.total_bytes),
            carve_out.map(|memory| memory.available_bytes),
        );
    };
    let carve_out = carve_out.unwrap_or(GpuMemory {
        total_bytes: 0,
        available_bytes: 0,
    });
    let gtt_free = read("mem_info_gtt_used").map(|used| gtt_total.saturating_sub(used));
    let available = gtt_free
        .zip(ram_available)
        .and_then(|(gtt_free, ram)| carve_out.available_bytes.checked_add(gtt_free.min(ram)));
    (carve_out.total_bytes.checked_add(gtt_total), available)
}

/// The card's `product_name`, which amdgpu writes when the board names itself, or else the maker
/// and the PCI vendor and device ids, such as `AMD GPU 1002:744c`.
fn card_name(device: &Path, maker: &str) -> String {
    let read = |field: &str| fs::read_to_string(device.join(field)).ok();
    if let Some(name) = read("product_name")
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
    {
        return name;
    }
    let number = |field: &str| {
        let text = read(field)?;
        u16::from_str_radix(text.trim().strip_prefix("0x")?, 16).ok()
    };
    match (number("vendor"), number("device")) {
        (Some(vendor), Some(product)) => format!("{maker} GPU {vendor:04x}:{product:04x}"),
        _ => format!("{maker} GPU"),
    }
}

/// One line of `nvidia-smi --query-gpu=pci.bus_id,name,memory.total,memory.free` in MiB. The name
/// may hold a comma, so the numbers are taken from the end. Total and free read each for itself:
/// a card whose free memory reads `[N/A]` keeps its total.
fn nvidia_device(line: &str) -> Option<GpuDevice> {
    let (address, rest) = line.split_once(',')?;
    let (rest, free) = rest.rsplit_once(',')?;
    let (name, total) = rest.rsplit_once(',')?;
    let mib = |value: &str| value.trim().parse::<u64>().ok()?.checked_mul(1024 * 1024);
    let name = name.trim();
    Some(GpuDevice {
        id: pci_id(address)?,
        backends: vec![GpuBackend::Cuda13, GpuBackend::Vulkan],
        name: if name.is_empty() { "NVIDIA GPU" } else { name }.to_owned(),
        total_bytes: mib(total).filter(|bytes| *bytes > 0),
        available_bytes: mib(free),
        unified: false,
    })
}

// Sources read on 2026-12-25 for the processor's own graphics:
// [amdgpu-info] https://github.com/torvalds/linux/blob/master/include/uapi/drm/amdgpu_drm.h
// (`DRM_AMDGPU_INFO`, `AMDGPU_INFO_DEV_INFO`, `struct drm_amdgpu_info_device`,
// `AMDGPU_IDS_FLAGS_FUSION`) and include/uapi/drm/drm.h (`DRM_COMMAND_BASE`, `DRM_IOW`)
// [amdgpu-memory] https://docs.kernel.org/gpu/amdgpu/driver-misc.html (`mem_info_vram_*`,
// `mem_info_gtt_*`)
// [qemu-igd] https://github.com/qemu/qemu/blob/master/docs/igd-assign.txt (IGD at 00:02.0)
// [mesa-anv] https://gitlab.freedesktop.org/mesa/mesa/-/blob/main/src/intel/vulkan/anv_physical_device.c
// (`anv_restrict_sys_heap_size`, `anv_init_meminfo` and the heap budget of
// `anv_GetPhysicalDeviceMemoryProperties2`)

/// The prerequisites of the vLLM ROCm package as this process meets them now (local-engines.md
/// 11.1): the C library, the amdgpu module, and read and write access to the compute and render
/// nodes the ROCm runtime opens.
pub(crate) fn rocm_host() -> RocmHost {
    RocmHost {
        glibc: glibc_version(),
        amdgpu: Path::new("/sys/module/amdgpu").is_dir(),
        kfd_access: read_write_access(Path::new("/dev/kfd")),
        render_node_access: amd_render_access(
            Path::new("/dev/dri"),
            Path::new("/sys/class/drm"),
            read_write_access,
        ),
    }
}

/// A render node on another GPU cannot supply ROCm's access to the AMD device.
fn amd_render_access(dri: &Path, drm: &Path, accessible: impl Fn(&Path) -> bool) -> bool {
    fs::read_dir(dri)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name();
            let node = entry.path();
            name.to_str()
                .and_then(|name| name.strip_prefix("renderD"))
                .is_some_and(|index| index.parse::<u32>().is_ok())
                && node
                    .metadata()
                    .is_ok_and(|meta| meta.file_type().is_char_device())
                && uses_amdgpu(&drm.join(name).join("device"))
                && accessible(&node)
        })
}

/// The glibc version, `2.39` or `2.35.9000`, as its major and minor numbers.
#[cfg(target_env = "gnu")]
fn glibc_version() -> Option<(u16, u16)> {
    // SAFETY: gnu_get_libc_version returns a pointer to a static NUL-terminated string that lives
    // as long as the process and is never written.
    let version = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
    let mut numbers = version.to_str().ok()?.split('.');
    let major = numbers.next()?.parse().ok()?;
    let minor = numbers.next()?;
    let digits = minor.bytes().take_while(u8::is_ascii_digit).count();
    Some((major, minor.get(..digits)?.parse().ok()?))
}

/// A C library other than glibc has no version the package can be checked against.
#[cfg(not(target_env = "gnu"))]
fn glibc_version() -> Option<(u16, u16)> {
    None
}

/// Whether the real user may read and write the node, as the ROCm runtime opens it.
fn read_write_access(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()))
    else {
        return false;
    };
    // SAFETY: path is NUL-terminated and valid for the duration of access.
    unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
}

pub(crate) fn covering_mount(path: &Path) -> Option<PathBuf> {
    let table = fs::read("/proc/self/mountinfo").ok()?;
    covering_mount_in(&table, path)
}

fn covering_mount_in(table: &[u8], path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    table
        .split(|&byte| byte == b'\n')
        .filter_map(|line| line.split(|&byte| byte == b' ').nth(4))
        .map(mount_path)
        .filter(|mount| mount.is_absolute() && path.starts_with(mount))
        .max_by_key(|mount| mount.as_os_str().len())
}

fn mount_path(mut field: &[u8]) -> PathBuf {
    let mut path = Vec::with_capacity(field.len());
    while let Some((&byte, rest)) = field.split_first() {
        let escaped = if byte == b'\\' {
            match rest.get(..3) {
                Some(b"040") => Some(b' '),
                Some(b"011") => Some(b'\t'),
                Some(b"012") => Some(b'\n'),
                Some(b"134") => Some(b'\\'),
                _ => None,
            }
        } else {
            None
        };
        if let Some(decoded) = escaped {
            path.push(decoded);
            field = &rest[3..];
        } else {
            path.push(byte);
            field = rest;
        }
    }
    PathBuf::from(OsString::from_vec(path))
}

#[cfg(test)]
mod tests {
    use super::super::process::STAT_READS;
    use super::*;
    use crate::ProcessIdentity;
    use std::cell::Cell;
    use std::path::PathBuf;

    #[test]
    fn mount_lookup_uses_the_deepest_matching_component_and_decodes_escapes() {
        let table = br"30 22 8:1 / / rw - ext4 /dev/root rw
37 30 8:2 / /mnt/model\040store rw - ext4 /dev/models rw
38 37 8:3 / /mnt/model\040store/blobs\134cache rw - ext4 /dev/blobs rw
39 30 8:4 / /mnt/model\040stores rw - ext4 /dev/unrelated rw";
        for (path, mount) in [
            ("/mnt/model store/manifests", "/mnt/model store"),
            (
                r"/mnt/model store/blobs\cache/sha256-123",
                r"/mnt/model store/blobs\cache",
            ),
            ("/mnt/model storehouse/blob", "/"),
        ] {
            assert_eq!(
                covering_mount_in(table, Path::new(path)).as_deref(),
                Some(Path::new(mount))
            );
        }
        assert_eq!(covering_mount_in(table, Path::new("/mnt/../var")), None);
    }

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

    struct ProcFixture(PathBuf);

    impl ProcFixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("ade-process-load-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        /// A fixture of its own, for a test that runs beside the one that uses `new`.
        fn named(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("ade-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self, stats: &[(u32, &str)]) {
            for (pid, fields) in stats {
                // Linux permits arbitrary bytes inside the parenthesized command name.
                self.write_process(*pid, b"fixture)\n\xff", fields);
            }
        }

        fn write_process(&self, pid: u32, comm: &[u8], fields: &str) -> PathBuf {
            let path = self.0.join(pid.to_string());
            fs::create_dir_all(&path).unwrap();
            let mut stat = format!("{pid} (").into_bytes();
            stat.extend_from_slice(comm);
            stat.extend_from_slice(b") ");
            stat.extend_from_slice(fields.as_bytes());
            fs::write(path.join("stat"), stat).unwrap();
            path
        }
    }

    impl Drop for ProcFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn project_pss_requires_every_selected_process_rollup() {
        let proc = ProcFixture::named("project-pss");
        proc.write(&[
            (
                100,
                "S 1 100 100 0 0 0 0 0 0 0 15 5 90 100 0 0 1 0 10 10000 10",
            ),
            (
                101,
                "R 100 101 100 0 0 0 0 0 0 0 60 20 90 100 0 0 1 0 11 10000 20",
            ),
            (
                200,
                "S 1 200 200 0 0 0 0 0 0 0 30 10 90 100 0 0 1 0 50 10000 30",
            ),
        ]);
        let rollup = "Pss_Anon: 12 kB\nPss_File: 40 kB\nPss_Shmem: 4 kB\n";
        fs::write(proc.0.join("100/smaps_rollup"), rollup).unwrap();
        let source = ProcSource {
            proc_root: &proc.0,
            cgroup_path: &|_| None,
        };
        let boot = BootId::parse("fixture-boot");
        let tree = |pid: u32, start: u64| RecordedTree {
            tag: pid.to_string(),
            root: ProcessIdentity {
                pid,
                started: start.to_string(),
                boot: boot.as_str().into(),
            },
            containment: Containment::Session {
                sid: pid,
                tty: None,
            },
            members: vec![],
        };
        let trees = [tree(100, 10), tree(200, 50)];
        let sample = || {
            sample_with_projects(
                &source,
                &boot,
                &trees,
                None,
                SampleOptions {
                    page_bytes: 4096,
                    core_pid: 1,
                    desktop_exe: None,
                    project_trees: Some(&[true, false]),
                },
            )
            .unwrap()
        };
        let partial = sample();
        assert_eq!(partial.trees[0].rss_bytes, 30 * 4096);
        assert!(matches!(
            partial.project_memory,
            ProjectMemorySample::Unavailable
        ));

        fs::write(proc.0.join("101/smaps_rollup"), rollup).unwrap();
        let ProjectMemorySample::Proportional(bytes) = sample().project_memory else {
            panic!("all selected rollups exist");
        };
        assert_eq!(bytes, [32 * 1024, 0]);
    }

    #[test]
    fn recorded_proc_trees_sum_cpu_deltas_and_rss_without_pid_reuse() {
        let proc = ProcFixture::new();
        // Fields from state through rss. Child CPU fields stay nonzero to catch
        // accidentally adding waited-for children to the process's own CPU.
        proc.write(&[
            (
                100,
                "S 1 100 100 0 0 0 0 0 0 0 15 5 90 100 0 0 1 0 10 10000 10",
            ),
            (
                101,
                "R 100 101 100 0 0 0 0 0 0 0 60 20 90 100 0 0 1 0 11 10000 20",
            ),
            (
                102,
                "R 101 102 102 0 0 0 0 0 0 0 30 10 90 100 0 0 1 0 12 10000 30",
            ),
            (
                104,
                "S 1 104 104 0 0 0 0 0 0 0 12 3 90 100 0 0 1 0 14 10000 4",
            ),
            (
                105,
                "R 104 105 105 0 0 0 0 0 0 0 9 2 90 100 0 0 1 0 15 10000 5",
            ),
            (
                106,
                "S 101 106 106 0 0 0 0 0 0 0 11 4 90 100 0 0 1 0 22 10000 6",
            ),
            (
                107,
                "R 106 107 107 0 0 0 0 0 0 0 20 5 90 100 0 0 1 0 23 10000 7",
            ),
            (
                200,
                "R 1 200 200 0 0 0 0 0 0 0 50 10 90 100 0 0 1 0 20 10000 40",
            ),
            (
                300,
                "R 1 300 300 0 0 0 0 0 0 0 15 5 90 100 0 0 1 0 30 10000 50",
            ),
            (
                301,
                "S 1 301 301 0 0 0 0 0 0 0 20 4 90 100 0 0 1 0 31 10000 7",
            ),
            (
                400,
                "R 1 400 400 0 0 0 0 0 0 0 50 20 90 100 0 0 1 0 40 10000 60",
            ),
            (
                401,
                "Z 400 401 400 0 0 0 0 0 0 0 1 2 90 100 0 0 1 0 41 10000 70",
            ),
            (
                402,
                "S 1 402 402 0 0 0 0 0 0 0 7 1 90 100 0 0 1 0 42 10000 2",
            ),
            (
                403,
                "S 400 400 400 0 0 0 0 0 0 0 7 1 90 100 0 0 1 0 43 10000 3",
            ),
        ]);
        let desktop_exe = Path::new("/opt/ade/ade-desktop");
        let desktop = proc.write_process(
            302,
            DESKTOP_EXE.as_bytes(),
            "S 1 302 302 0 0 0 0 0 0 0 30 10 90 100 0 0 1 0 32 10000 9",
        );
        std::os::unix::fs::symlink(desktop_exe, desktop.join("exe")).unwrap();
        let unrelated = proc.write_process(
            303,
            DESKTOP_EXE.as_bytes(),
            "S 1 303 303 0 0 0 0 0 0 0 3 1 90 100 0 0 1 0 33 10000 3",
        );
        std::os::unix::fs::symlink("/home/user/bin/ade-desktop", unrelated.join("exe")).unwrap();
        let boot = BootId::parse("fixture-boot");
        let identity = |pid, start: u64| ProcessIdentity {
            pid,
            started: start.to_string(),
            boot: boot.as_str().into(),
        };
        let record = |pid: u32, start, members| RecordedTree {
            tag: pid.to_string(),
            root: identity(pid, start),
            containment: Containment::Session {
                sid: pid,
                tty: None,
            },
            members,
        };
        let trees = [
            record(100, 10, vec![identity(104, 14)]),
            record(200, 20, vec![identity(104, 14), identity(106, 22)]),
            record(400, 39, vec![identity(402, 42)]),
        ];
        let previous = ProcessTicks::from([
            ((100, 10), 10),
            ((101, 11), 40),
            ((102, 12), 10),
            ((104, 14), 10),
            ((105, 15), 1),
            ((106, 22), 5),
            ((107, 23), 5),
            ((200, 20), 30),
            ((300, 30), 10),
            ((301, 31), 4),
            ((302, 32), 10),
            ((400, 39), 2),
        ]);
        let next = read_processes(
            &proc.0,
            &boot,
            &trees,
            Some(&previous),
            4096,
            301,
            Some(desktop_exe),
        )
        .unwrap();
        let load = |row: &ProcessCounters| (row.count, row.cpu_ticks, row.rss_bytes);
        assert_eq!(load(&next.trees[0]), (5, 95, 69 * 4096));
        assert_eq!(load(&next.trees[1]), (3, 60, 53 * 4096));
        assert_eq!(load(&next.trees[2]), (1, 0, 2 * 4096));
        assert_eq!(load(&next.adehq), (2, 50, 16 * 4096));
        assert_eq!(load(&next.other), (4, 10, 116 * 4096));
        assert_eq!(next.ticks.get(&(400, 40)), Some(&70));
        assert!(!next.ticks.contains_key(&(401, 41)));
    }

    #[test]
    fn an_accessible_intel_render_node_cannot_supply_rocm_access() {
        let root = ProcFixture::named("drm-render");
        let dri = root.0.join("dri");
        let drm = root.0.join("drm");
        fs::create_dir_all(&dri).unwrap();
        for (name, driver) in [("renderD128", "i915"), ("renderD129", "amdgpu")] {
            let device = drm.join(name).join("device");
            fs::create_dir_all(&device).unwrap();
            std::os::unix::fs::symlink(driver, device.join("driver")).unwrap();
            // The fixture needs a character device, but never opens it or reads a real GPU.
            std::os::unix::fs::symlink("/dev/null", dri.join(name)).unwrap();
        }
        assert!(!amd_render_access(&dri, &drm, |node| node.ends_with("renderD128")));
        assert!(amd_render_access(&dri, &drm, |node| node.ends_with("renderD129")));
        fs::remove_file(dri.join("renderD129")).unwrap();
        fs::write(dri.join("renderD129"), []).unwrap();
        assert!(!amd_render_access(&dri, &drm, |_| true));
    }

    #[test]
    fn amd_cards_report_their_address_memory_and_whether_a_screen_may_be_connected() {
        let root = ProcFixture::named("drm-cards");
        let drm = root.0.join("drm");
        let add = |index: u32, bus: &str, driver: &str, boot: &str, connectors: &[(&str, &str)]| {
            let device = root.0.join(format!("0000:{bus}:00.0"));
            fs::create_dir_all(&device).unwrap();
            std::os::unix::fs::symlink(
                format!("/sys/bus/pci/drivers/{driver}"),
                device.join("driver"),
            )
            .unwrap();
            fs::write(device.join("boot_vga"), format!("{boot}\n")).unwrap();
            fs::write(device.join("mem_info_vram_total"), "24000\n").unwrap();
            fs::write(device.join("mem_info_vram_used"), "4000\n").unwrap();
            let card = drm.join(format!("card{index}"));
            fs::create_dir_all(&card).unwrap();
            std::os::unix::fs::symlink(&device, card.join("device")).unwrap();
            for (connector, status) in connectors {
                let connector = drm.join(format!("card{index}-{connector}"));
                fs::create_dir(&connector).unwrap();
                fs::write(connector.join("status"), format!("{status}\n")).unwrap();
            }
        };
        let off = ("DP-1", "disconnected");
        add(1, "03", "amdgpu", "0", &[off, ("Writeback-1", "unknown")]);
        // Its connector's name begins with the name of card1.
        add(10, "0c", "amdgpu", "0", &[off, ("HDMI-A-1", "connected")]);
        add(2, "43", "amdgpu", "0", &[("DP-1", "unknown")]);
        // The boot card, whose monitor may be asleep, and a boot card without connectors.
        add(3, "63", "amdgpu", "1", &[off]);
        add(4, "83", "amdgpu", "1", &[]);
        add(5, "a3", "i915", "0", &[("eDP-1", "connected")]);
        add(6, "c3", "amdgpu", "0", &[off]);
        fs::remove_file(drm.join("card6-DP-1").join("status")).unwrap();
        fs::remove_file(root.0.join("0000:c3:00.0").join("mem_info_vram_used")).unwrap();

        let mut cards = amd_cards(&drm);
        cards.sort_by(|one, other| one.id.cmp(&other.id));
        let memory = Some(GpuMemory {
            total_bytes: 24_000,
            available_bytes: 20_000,
        });
        let expected = [
            ("pci:0000:03:00.0", memory, false),
            ("pci:0000:0c:00.0", memory, true),
            ("pci:0000:43:00.0", memory, true),
            ("pci:0000:63:00.0", memory, true),
            ("pci:0000:83:00.0", memory, false),
            ("pci:0000:c3:00.0", None, true),
        ]
        .map(|(id, memory, may_have_screen)| CardMemory {
            id: id.into(),
            driver: CardDriver::Amdgpu,
            memory,
            may_have_screen,
        });
        assert_eq!(cards, expected);
    }

    #[test]
    fn nvidia_cards_count_as_having_a_screen_unless_the_display_is_disabled() {
        const MIB: u64 = 1024 * 1024;
        let readings = "00000000:01:00.0, 24564, 20000\n00000000:C1:00.0, 24564, 24000\n\
                        00000000:C2:00.0, [N/A], [N/A]\n";
        let displays = "00000000:01:00.0, Enabled\n00000000:C1:00.0, Disabled\n\
                        00000000:C2:00.0, [N/A]\n";
        let card = |id: &str, free: Option<u64>, may_have_screen| CardMemory {
            id: id.into(),
            driver: CardDriver::Nvidia,
            memory: free.map(|free| GpuMemory {
                total_bytes: 24_564 * MIB,
                available_bytes: free * MIB,
            }),
            may_have_screen,
        };
        assert_eq!(
            nvidia_cards(readings, Some(displays)),
            [
                card("pci:0000:01:00.0", Some(20_000), true),
                card("pci:0000:c1:00.0", Some(24_000), false),
                card("pci:0000:c2:00.0", None, true),
            ]
        );
        // The driver refused the display query.
        assert!(
            nvidia_cards(readings, None)
                .iter()
                .all(|card| card.may_have_screen)
        );
    }

    /// A `drm` class folder of cards, each a link to its PCI device folder as the kernel has it.
    struct DrmFixture {
        root: ProcFixture,
        drm: PathBuf,
    }

    impl DrmFixture {
        fn named(name: &str) -> Self {
            let root = ProcFixture::named(name);
            let drm = root.0.join("drm");
            fs::create_dir_all(&drm).unwrap();
            Self { root, drm }
        }

        /// `card<index>` on the device at `bus` with `driver` and the files of `fields`.
        fn card(&self, index: u32, bus: &str, driver: &str, fields: &[(&str, &str)]) {
            let device = self.root.0.join(format!("0000:{bus}:00.0"));
            fs::create_dir_all(&device).unwrap();
            let link = device.join("driver");
            if fs::symlink_metadata(&link).is_err() {
                std::os::unix::fs::symlink(format!("/sys/bus/pci/drivers/{driver}"), link).unwrap();
            }
            for (field, contents) in fields {
                fs::write(device.join(field), contents).unwrap();
            }
            let card = self.drm.join(format!("card{index}"));
            fs::create_dir_all(&card).unwrap();
            if fs::symlink_metadata(card.join("device")).is_err() {
                std::os::unix::fs::symlink(&device, card.join("device")).unwrap();
            }
        }

        /// `card<index>` on the device at the full PCI `address` with `driver` and `fields`.
        fn card_at(&self, index: u32, address: &str, driver: &str, fields: &[(&str, &str)]) {
            let device = self.root.0.join(address);
            fs::create_dir_all(&device).unwrap();
            std::os::unix::fs::symlink(
                format!("/sys/bus/pci/drivers/{driver}"),
                device.join("driver"),
            )
            .unwrap();
            for (field, contents) in fields {
                fs::write(device.join(field), contents).unwrap();
            }
            let card = self.drm.join(format!("card{index}"));
            fs::create_dir_all(&card).unwrap();
            std::os::unix::fs::symlink(&device, card.join("device")).unwrap();
        }

        /// The card is unplugged: the kernel drops its folder and its device.
        fn remove(&self, index: u32, bus: &str) {
            fs::remove_dir_all(self.drm.join(format!("card{index}"))).unwrap();
            fs::remove_dir_all(self.root.0.join(format!("0000:{bus}:00.0"))).unwrap();
        }

        fn ids(&self, nvidia: &str) -> Vec<String> {
            drm_devices(&self.drm, nvidia)
                .into_iter()
                .map(|device| device.id)
                .collect()
        }
    }

    const RADEON_MEMORY: [(&str, &str); 4] = [
        ("mem_info_vram_total", "25753026560\n"),
        ("mem_info_vram_used", "1073741824\n"),
        ("vendor", "0x1002\n"),
        ("device", "0x744c\n"),
    ];

    #[test]
    fn gpu_devices_list_in_card_index_order_with_ids_backends_names_and_memory() {
        let fixture = DrmFixture::named("gpu-devices-order");
        fixture.card(10, "43", "amdgpu", &RADEON_MEMORY);
        fixture.card(2, "03", "amdgpu", &RADEON_MEMORY);
        fixture.card(
            2,
            "03",
            "amdgpu",
            &[("product_name", "AMD Radeon RX 7900 XTX\n")],
        );
        fs::create_dir_all(fixture.drm.join("card2-DP-1")).unwrap();
        fs::create_dir_all(fixture.drm.join("renderD128")).unwrap();
        let radeon = |id: &str, name: &str| GpuDevice {
            id: id.into(),
            backends: vec![GpuBackend::Rocm, GpuBackend::Hip, GpuBackend::Vulkan],
            name: name.into(),
            total_bytes: Some(25_753_026_560),
            available_bytes: Some(24_679_284_736),
            unified: false,
        };
        assert_eq!(
            drm_devices(&fixture.drm, ""),
            [
                radeon("pci:0000:03:00.0", "AMD Radeon RX 7900 XTX"),
                radeon("pci:0000:43:00.0", "AMD GPU 1002:744c"),
            ]
        );
    }

    #[test]
    fn a_gpu_device_has_the_id_card_memory_gives_the_same_card() {
        let fixture = DrmFixture::named("gpu-devices-same-id");
        fixture.card(1, "c3", "amdgpu", &RADEON_MEMORY);
        let card = amd_cards(&fixture.drm).remove(0);
        let device = drm_devices(&fixture.drm, "").remove(0);
        assert_eq!(device.id, card.id);
        assert_eq!(device.id, "pci:0000:c3:00.0");
    }

    #[test]
    fn nvidia_gpus_take_the_reading_of_their_address_in_card_order_then_the_rest() {
        const MIB: u64 = 1024 * 1024;
        let fixture = DrmFixture::named("gpu-devices-nvidia");
        fixture.card(0, "01", "nvidia", &[]);
        fixture.card(1, "03", "amdgpu", &RADEON_MEMORY);
        fixture.card(
            2,
            "02",
            "nvidia",
            &[("vendor", "0x10de\n"), ("device", "0x2684\n")],
        );
        let readings = "00000000:81:00.0, NVIDIA RTX A4000, 16376, [N/A]\n\
                        00000000:01:00.0, NVIDIA GeForce RTX 4090, 24564, 23000\n";
        let devices = drm_devices(&fixture.drm, readings);
        let ids: Vec<&str> = devices.iter().map(|device| device.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "pci:0000:01:00.0",
                "pci:0000:03:00.0",
                "pci:0000:02:00.0",
                "pci:0000:81:00.0"
            ]
        );
        assert_eq!(
            devices[0],
            GpuDevice {
                id: "pci:0000:01:00.0".into(),
                backends: vec![GpuBackend::Cuda13, GpuBackend::Vulkan],
                name: "NVIDIA GeForce RTX 4090".into(),
                total_bytes: Some(24_564 * MIB),
                available_bytes: Some(23_000 * MIB),
                unified: false,
            }
        );
        // nvidia-smi gave no reading for this card: it lists, and unknown is never enough.
        assert_eq!(devices[2].name, "NVIDIA GPU 10de:2684");
        assert_eq!(devices[2].total_bytes, None);
        assert_eq!(devices[3].name, "NVIDIA RTX A4000");
        assert_eq!(devices[3].total_bytes, Some(16_376 * MIB));
        assert_eq!(devices[3].available_bytes, None);
    }

    #[test]
    fn a_removed_gpu_is_gone_from_the_next_list_and_the_others_keep_their_ids() {
        let fixture = DrmFixture::named("gpu-devices-removed");
        fixture.card(0, "03", "amdgpu", &RADEON_MEMORY);
        fixture.card(1, "43", "amdgpu", &RADEON_MEMORY);
        fixture.card(2, "83", "amdgpu", &RADEON_MEMORY);
        assert_eq!(
            fixture.ids(""),
            ["pci:0000:03:00.0", "pci:0000:43:00.0", "pci:0000:83:00.0"]
        );
        fixture.remove(1, "43");
        assert_eq!(fixture.ids(""), ["pci:0000:03:00.0", "pci:0000:83:00.0"]);
        // The kernel numbers a card plugged back in anew; its slot gives it the same id.
        fixture.card(7, "43", "amdgpu", &RADEON_MEMORY);
        assert_eq!(
            fixture.ids(""),
            ["pci:0000:03:00.0", "pci:0000:83:00.0", "pci:0000:43:00.0"]
        );
        // A card whose device is gone between the listing and the read is left out.
        fs::remove_dir_all(fixture.root.0.join("0000:83:00.0")).unwrap();
        assert_eq!(fixture.ids(""), ["pci:0000:03:00.0", "pci:0000:43:00.0"]);
    }

    #[test]
    fn intel_gpus_run_vulkan_and_other_drivers_are_left_out() {
        let fixture = DrmFixture::named("gpu-devices-drivers");
        fixture.card(
            0,
            "00",
            "i915",
            &[("vendor", "0x8086\n"), ("device", "0xa780\n")],
        );
        fixture.card(1, "05", "simpledrm", &[]);
        fixture.card(2, "06", "virtio-pci", &[]);
        fixture.card(3, "07", "amdgpu", &[]);
        let devices = drm_devices(&fixture.drm, "");
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].backends, [GpuBackend::Vulkan]);
        assert_eq!(devices[0].name, "Intel GPU 8086:a780");
        assert_eq!(devices[0].total_bytes, None);
        // An amdgpu card without a memory reading still lists, with none.
        assert_eq!(devices[1].name, "AMD GPU");
        assert_eq!(devices[1].total_bytes, None);
        assert_eq!(devices[1].available_bytes, None);
    }

    /// The bytes of `struct drm_amdgpu_info_device` up to `ids_flags`, with `flags` there.
    fn device_info(flags: u64) -> Vec<u8> {
        let mut info = vec![0xa5; IDS_FLAGS_OFFSET];
        info.extend_from_slice(&flags.to_ne_bytes());
        info
    }

    #[test]
    fn the_driver_names_an_apu_by_the_fusion_bit_of_its_device_flags() {
        assert_eq!(
            fusion_flag(&device_info(AMDGPU_IDS_FLAGS_FUSION)),
            Some(true)
        );
        // Other flags, such as the preemption of a discrete card, are no fusion.
        assert_eq!(fusion_flag(&device_info(0x6)), Some(false));
        assert_eq!(fusion_flag(&device_info(0x7)), Some(true));
        // A short answer names nothing.
        assert_eq!(fusion_flag(&device_info(1)[..IDS_FLAGS_OFFSET + 4]), None);
    }

    #[test]
    fn a_card_is_asked_through_its_render_node() {
        let fixture = DrmFixture::named("gpu-devices-render-node");
        fixture.card(1, "c4", "amdgpu", &[]);
        let device = fixture.drm.join("card1/device");
        assert_eq!(render_node(&device), None);
        fs::create_dir_all(device.join("drm/card1")).unwrap();
        fs::create_dir_all(device.join("drm/renderDx")).unwrap();
        assert_eq!(render_node(&device), None);
        fs::create_dir_all(device.join("drm/renderD129")).unwrap();
        assert_eq!(
            render_node(&device),
            Some(PathBuf::from("/dev/dri/renderD129"))
        );
    }

    /// An APU with 512 MiB of carve-out and 31 GiB of GTT, of which 1 GiB is in use.
    const APU_MEMORY: [(&str, &str); 4] = [
        ("mem_info_vram_total", "536870912\n"),
        ("mem_info_vram_used", "134217728\n"),
        ("mem_info_gtt_total", "33285996544\n"),
        ("mem_info_gtt_used", "1073741824\n"),
    ];

    #[test]
    fn an_apu_may_use_its_carve_out_and_the_gtt_and_free_gtt_counts_as_far_as_ram_is_free() {
        const GIB: u64 = 1 << 30;
        let fixture = DrmFixture::named("gpu-devices-apu-memory");
        fixture.card(1, "c4", "amdgpu", &APU_MEMORY);
        let device = fixture.drm.join("card1/device");
        let total = Some(536_870_912 + 33_285_996_544);
        // 384 MiB of carve-out free, and 30 GiB of GTT while RAM has more free.
        assert_eq!(
            apu_memory(&device, Some(40 * GIB)),
            (total, Some(402_653_184 + 32_212_254_720))
        );
        // Only 12 GiB of RAM free: the GTT is that RAM.
        assert_eq!(
            apu_memory(&device, Some(12 * GIB)),
            (total, Some(402_653_184 + 12 * GIB))
        );
        // Unknown free RAM leaves the free memory unknown, never enough.
        assert_eq!(apu_memory(&device, None), (total, None));
    }

    #[test]
    fn an_apu_without_a_gtt_reading_counts_its_carve_out_alone() {
        let fixture = DrmFixture::named("gpu-devices-apu-carve-out");
        fixture.card(1, "c4", "amdgpu", &APU_MEMORY[..2]);
        let device = fixture.drm.join("card1/device");
        assert_eq!(
            apu_memory(&device, Some(1 << 34)),
            (Some(536_870_912), Some(402_653_184))
        );
        // A GTT reading without its use gives the total and leaves the free memory unknown.
        fixture.card(1, "c4", "amdgpu", &APU_MEMORY[..3]);
        assert_eq!(
            apu_memory(&device, Some(1 << 34)),
            (Some(536_870_912 + 33_285_996_544), None)
        );
    }

    /// The driver's answer for one render node; every other node refuses the query.
    fn answers(node: &'static str, apu: bool) -> impl Fn(&Path) -> Option<bool> {
        move |asked: &Path| (asked == Path::new(node)).then_some(apu)
    }

    const RAM: SystemMemory = SystemMemory {
        total_bytes: Some(1 << 36),
        available_bytes: Some(1 << 35),
    };

    #[test]
    fn an_apu_lists_as_unified_with_the_memory_it_may_use_and_a_discrete_card_as_before() {
        let fixture = DrmFixture::named("gpu-devices-apu");
        fixture.card(0, "03", "amdgpu", &RADEON_MEMORY);
        fixture.card(1, "c4", "amdgpu", &APU_MEMORY);
        for (index, node) in [(0, "renderD128"), (1, "renderD129")] {
            let drm = fixture.drm.join(format!("card{index}/device/drm/{node}"));
            fs::create_dir_all(drm).unwrap();
        }
        let fusion = |node: &Path| Some(node == Path::new("/dev/dri/renderD129"));
        let devices = devices_sharing(&fixture.drm, "", RAM, &fusion);
        assert_eq!(devices[0].id, "pci:0000:03:00.0");
        assert!(!devices[0].unified);
        assert_eq!(devices[0].total_bytes, Some(25_753_026_560));
        assert_eq!(
            devices[1],
            GpuDevice {
                id: "pci:0000:c4:00.0".into(),
                backends: vec![GpuBackend::Rocm, GpuBackend::Hip, GpuBackend::Vulkan],
                name: "AMD GPU".into(),
                total_bytes: Some(536_870_912 + 33_285_996_544),
                available_bytes: Some(402_653_184 + 32_212_254_720),
                unified: true,
            }
        );
        // A driver that does not answer leaves the card discrete, with its carve-out alone.
        let silent = devices_sharing(&fixture.drm, "", RAM, &|_: &Path| None).remove(1);
        assert!(!silent.unified);
        assert_eq!(silent.total_bytes, Some(536_870_912));
    }

    #[test]
    fn a_card_asleep_is_not_woken_to_ask_and_lists_as_discrete() {
        let fixture = DrmFixture::named("gpu-devices-asleep");
        fixture.card(1, "03", "amdgpu", &RADEON_MEMORY);
        let device = fixture.drm.join("card1/device");
        fs::create_dir_all(device.join("drm/renderD128")).unwrap();
        fs::create_dir_all(device.join("power")).unwrap();
        fs::write(device.join("power/runtime_status"), "active\n").unwrap();
        assert!(amdgpu_apu(&device, &answers("/dev/dri/renderD128", true)));
        fs::write(device.join("power/runtime_status"), "suspended\n").unwrap();
        let asked = Cell::new(0);
        let counting = |_: &Path| {
            asked.set(asked.get() + 1);
            Some(true)
        };
        let listed = devices_sharing(&fixture.drm, "", RAM, &counting).remove(0);
        assert_eq!(asked.get(), 0);
        assert!(!listed.unified);
        assert_eq!(listed.total_bytes, Some(25_753_026_560));
        assert_eq!(listed.available_bytes, Some(24_679_284_736));
    }

    #[test]
    fn intel_graphics_of_the_processor_is_unified_and_sized_by_the_heap_its_vulkan_driver_offers() {
        let fixture = DrmFixture::named("gpu-devices-intel-integrated");
        let intel = [("vendor", "0x8086\n"), ("device", "0x7d55\n")];
        fixture.card_at(0, "0000:00:02.0", "i915", &intel);
        fixture.card_at(1, "0000:03:00.0", "xe", &intel);
        fixture.card_at(2, "0000:00:02.1", "i915", &intel);
        let meminfo = "MemTotal:       32617472 kB\nMemFree:         1000000 kB\n\
                       MemAvailable:   20971520 kB\n";
        let ram = SystemMemory::read(meminfo);
        assert_eq!(
            ram,
            SystemMemory {
                total_bytes: Some(32_617_472 * 1024),
                available_bytes: Some(20_971_520 * 1024),
            }
        );
        let devices = devices_sharing(&fixture.drm, "", ram, &|_: &Path| None);
        assert_eq!(
            devices[0],
            GpuDevice {
                id: "pci:0000:00:02.0".into(),
                backends: vec![GpuBackend::Vulkan],
                name: "Intel GPU 8086:7d55".into(),
                // Three quarters of RAM, and nine tenths of the free RAM below that.
                total_bytes: Some(32_617_472 * 1024 / 4 * 3),
                available_bytes: Some(20_971_520 * 1024 / 10 * 9),
                unified: true,
            }
        );
        // An Arc card on its own bus, and another function of bus 0, are discrete.
        for card in &devices[1..] {
            assert!(!card.unified);
            assert_eq!((card.total_bytes, card.available_bytes), (None, None));
        }
        // Unknown system memory is no reading.
        let unknown =
            devices_sharing(&fixture.drm, "", SystemMemory::default(), &|_: &Path| None).remove(0);
        assert!(unknown.unified);
        assert_eq!((unknown.total_bytes, unknown.available_bytes), (None, None));
    }

    #[test]
    fn intel_graphics_takes_half_of_ram_under_xe_or_at_4_gib_and_its_free_memory_stays_in_the_heap()
    {
        const GIB: u64 = 1 << 30;
        let ram = |total: u64, available: u64| SystemMemory {
            total_bytes: Some(total),
            available_bytes: Some(available),
        };
        assert_eq!(
            intel_memory("xe", ram(32 * GIB, 20 * GIB)),
            (Some(16 * GIB), Some(16 * GIB / 10 * 9))
        );
        assert_eq!(
            intel_memory("i915", ram(4 * GIB, 3 * GIB)),
            (Some(2 * GIB), Some(2 * GIB / 10 * 9))
        );
        assert_eq!(
            intel_memory("i915", ram(8 * GIB, GIB)),
            (Some(6 * GIB), Some(GIB / 10 * 9))
        );
        let unread = SystemMemory {
            total_bytes: Some(8 * GIB),
            available_bytes: None,
        };
        assert_eq!(intel_memory("i915", unread), (Some(6 * GIB), None));
    }

    #[test]
    fn a_process_sample_reads_each_stat_once_and_reuses_it_for_cgroup_members() {
        let proc = ProcFixture::named("process-load-reads");
        proc.write(&[
            (
                100,
                "S 1 100 100 0 0 0 0 0 0 0 15 5 90 100 0 0 1 0 10 10000 10",
            ),
            (
                101,
                "R 100 101 100 0 0 0 0 0 0 0 60 20 90 100 0 0 1 0 11 10000 20",
            ),
            (
                200,
                "R 1 200 200 0 0 0 0 0 0 0 50 10 90 100 0 0 1 0 20 10000 40",
            ),
            (
                500,
                "S 1 500 500 0 0 0 0 0 0 0 30 10 90 100 0 0 1 0 50 10000 30",
            ),
            (
                501,
                "R 500 501 500 0 0 0 0 0 0 0 20 5 90 100 0 0 1 0 51 10000 7",
            ),
            (
                502,
                "S 1 502 502 0 0 0 0 0 0 0 7 1 90 100 0 0 1 0 52 10000 3",
            ),
            (
                503,
                "S 1 503 503 0 0 0 0 0 0 0 7 1 90 100 0 0 1 0 49 10000 5",
            ),
        ]);
        // The unit also lists 503, which started before the tree's root and so stays in `other`.
        let cgroup_root = proc.0.join("cgroup");
        let unit = cgroup_root.join("ade-tree-fixture");
        fs::create_dir_all(unit.join("child")).unwrap();
        fs::write(unit.join("cgroup.procs"), "500\n501\n503\n").unwrap();
        fs::write(unit.join("child").join("cgroup.procs"), "502\n").unwrap();
        let source = ProcSource {
            proc_root: &proc.0,
            cgroup_path: &|path: &str| Some(cgroup_root.join(path.trim_start_matches('/'))),
        };
        let boot = BootId::parse("fixture-boot");
        let root = |pid: u32, start: u64| ProcessIdentity {
            pid,
            started: start.to_string(),
            boot: boot.as_str().into(),
        };
        let trees = [
            RecordedTree {
                tag: "session".into(),
                root: root(100, 10),
                containment: Containment::Session {
                    sid: 100,
                    tty: None,
                },
                members: vec![],
            },
            RecordedTree {
                tag: "cgroup".into(),
                root: root(500, 50),
                containment: Containment::Cgroup {
                    path: "/ade-tree-fixture".into(),
                },
                members: vec![],
            },
        ];

        let before = STAT_READS.with(Cell::get);
        let sample = sample_processes(&source, &boot, &trees, None, 4096, 1, None).unwrap();
        let reads = STAT_READS.with(Cell::get) - before;

        // One `stat` read for each of the seven processes; the walks and the unit add none.
        assert_eq!(reads, 7);
        let load = |row: &ProcessCounters| (row.count, row.rss_bytes);
        assert_eq!(load(&sample.trees[0]), (2, 30 * 4096));
        assert_eq!(load(&sample.trees[1]), (3, 40 * 4096));
        assert_eq!(load(&sample.other), (2, 45 * 4096));
    }
}
