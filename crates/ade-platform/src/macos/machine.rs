//! Machine and per-process load on macOS (core-ipc 7.3, #37): the Mach host counters for the
//! machine, libproc for each process. CPU on both sides is counted in nanoseconds, so a process's
//! share of the machine keeps the precision of its own times.
use std::collections::{HashMap, HashSet};
use std::io;
use std::mem::{MaybeUninit, offset_of, size_of};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::libproc::{self, ProcInfo, gone, positive_pid};
use crate::portable::names::DESKTOP_EXE;
use crate::unix::machine::disk_space;
use crate::{
    BootId, Containment, CpuCounters, DiskSpace, MachineCounters, MachineLoadSource, PlatformError,
    ProcessCounters, ProcessSample, ProcessTicks, RecordedTree,
};

/// The time one process sample may take, as on Linux. Half of it goes to the snapshot.
const SAMPLE_BOUND: Duration = Duration::from_secs(2);

/// Tick counters in `host_cpu_load_info`: user, system, idle and nice.
const CPU_STATES: usize = libc::CPU_STATE_MAX as usize;

#[derive(Default)]
pub(super) struct MacMachineLoad {
    /// The host's tick counters carried past their 32-bit wrap (core-ipc 7.3).
    ticks: Mutex<WideTicks>,
}

impl MachineLoadSource for MacMachineLoad {
    fn read(&self, projects_root: &Path) -> Result<MachineCounters, PlatformError> {
        let raw = host_cpu_ticks()?;
        let ticks = self
            .ticks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .advance(raw);
        let cpu = cpu_counters(ticks, tick_nanoseconds()?).ok_or_else(invalid_counters)?;
        let ram_used_bytes =
            memory_used(&host_vm_statistics()?, page_bytes()?).ok_or_else(invalid_counters)?;
        let ram_total_bytes = memory_total()?;
        let disk = disk_space(projects_root)
            .map_err(|cause| PlatformError::io("read projects filesystem space", cause))?;
        Ok(MachineCounters {
            cpu,
            ram_used_bytes,
            ram_total_bytes,
            disk_available_bytes: disk.available_bytes,
            disk_total_bytes: disk.total_bytes,
            load_1m_hundredths: load_hundredths()?,
        })
    }

    fn read_processes(
        &self,
        boot: &BootId,
        trees: &[RecordedTree],
        previous: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        let desktop_exe = crate::own_exe()
            .ok()
            .and_then(|core| std::fs::canonicalize(core.with_file_name(DESKTOP_EXE)).ok());
        sample_processes(
            boot,
            trees,
            previous,
            std::process::id(),
            desktop_exe.as_deref(),
        )
    }

    fn disk_space(&self, path: &Path) -> Result<DiskSpace, PlatformError> {
        disk_space(path).map_err(|error| PlatformError::io("read the volume's free space", error))
    }
}

/// Each host counter is a `natural_t` that a busy machine wraps after weeks. The last raw value
/// and the widened sum let a long-running core keep its deltas across a wrap.
#[derive(Default)]
struct WideTicks {
    last: Option<[u32; CPU_STATES]>,
    wide: [u64; CPU_STATES],
}

impl WideTicks {
    fn advance(&mut self, raw: [u32; CPU_STATES]) -> [u64; CPU_STATES] {
        for (state, value) in raw.iter().enumerate() {
            let step = match self.last {
                Some(last) => value.wrapping_sub(last[state]),
                None => *value,
            };
            self.wide[state] = self.wide[state].saturating_add(u64::from(step));
        }
        self.last = Some(raw);
        self.wide
    }
}

fn cpu_counters(ticks: [u64; CPU_STATES], tick_nanoseconds: u64) -> Option<CpuCounters> {
    let total = ticks.iter().copied().try_fold(0_u64, u64::checked_add)?;
    let idle = ticks[libc::CPU_STATE_IDLE as usize];
    Some(CpuCounters {
        total: total.checked_mul(tick_nanoseconds)?,
        idle: idle.checked_mul(tick_nanoseconds)?,
    })
}

/// App memory (internal pages less purgeable ones), wired and compressed pages: the memory that
/// neither file cache nor free pages account for.
fn memory_used(stats: &libc::vm_statistics64, page_bytes: u64) -> Option<u64> {
    let app = u64::from(stats.internal_page_count).saturating_sub(stats.purgeable_count.into());
    app.checked_add(stats.wire_count.into())?
        .checked_add(stats.compressor_page_count.into())?
        .checked_mul(page_bytes)
}

fn mach_nanoseconds(time: u64, timebase: (u32, u32)) -> u64 {
    let (numer, denom) = timebase;
    u64::try_from(u128::from(time) * u128::from(numer) / u128::from(denom.max(1)))
        .unwrap_or(u64::MAX)
}

fn invalid_counters() -> PlatformError {
    PlatformError::io("read machine counters", io::ErrorKind::InvalidData.into())
}

fn mach_failure(op: &'static str, code: libc::kern_return_t) -> PlatformError {
    PlatformError::io(op, io::Error::other(format!("Mach call returned {code}")))
}

/// The host port, taken once: each `mach_host_self` adds a user reference to the send right, and a
/// sample every five seconds would pile them up for the life of the core.
#[expect(
    deprecated,
    reason = "libc points to the mach2 crate for the Mach calls; ade-platform takes no new crate for one call"
)]
fn host_port() -> libc::mach_port_t {
    static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
    // SAFETY: mach_host_self takes no arguments and returns a send right to this host's port.
    *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
}

/// The ratio that turns Mach time units, the unit of `rusage_info` times, into nanoseconds.
#[expect(
    deprecated,
    reason = "libc points to the mach2 crate for the Mach calls; ade-platform takes no new crate for one call"
)]
fn timebase() -> (u32, u32) {
    static TIMEBASE: OnceLock<(u32, u32)> = OnceLock::new();
    *TIMEBASE.get_or_init(|| {
        let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: info is writable storage of the structure the call fills.
        let code = unsafe { libc::mach_timebase_info(&mut info) };
        if code == libc::KERN_SUCCESS && info.numer != 0 && info.denom != 0 {
            (info.numer, info.denom)
        } else {
            (1, 1)
        }
    })
}

fn host_cpu_ticks() -> Result<[u32; CPU_STATES], PlatformError> {
    let mut info = MaybeUninit::<libc::host_cpu_load_info>::uninit();
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: info has room for count integers, the size of host_cpu_load_info.
    let code = unsafe {
        libc::host_statistics(
            host_port(),
            libc::HOST_CPU_LOAD_INFO,
            info.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if code != libc::KERN_SUCCESS {
        return Err(mach_failure("read the host's CPU ticks", code));
    }
    if count != libc::HOST_CPU_LOAD_INFO_COUNT {
        return Err(invalid_counters());
    }
    // SAFETY: the call succeeded and wrote the whole structure.
    Ok(unsafe { info.assume_init() }.cpu_ticks)
}

fn host_vm_statistics() -> Result<libc::vm_statistics64, PlatformError> {
    // A kernel older than libc's declaration fills fewer fields; the zeroed rest is never read.
    let mut stats = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: stats has room for count integers, the size of vm_statistics64.
    let code = unsafe {
        libc::host_statistics64(
            host_port(),
            libc::HOST_VM_INFO64,
            stats.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if code != libc::KERN_SUCCESS {
        return Err(mach_failure("read the host's memory pages", code));
    }
    let needed = offset_of!(libc::vm_statistics64, internal_page_count) + size_of::<u32>();
    if (count as usize) * size_of::<libc::integer_t>() < needed {
        return Err(invalid_counters());
    }
    // SAFETY: every field is an integer, for which zero is valid, and the kernel wrote the rest.
    Ok(unsafe { stats.assume_init() })
}

fn tick_nanoseconds() -> Result<u64, PlatformError> {
    // SAFETY: sysconf takes a constant and does not access caller memory.
    let hertz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(hertz)
        .ok()
        .filter(|&hertz| hertz > 0)
        .map(|hertz| 1_000_000_000 / hertz)
        .ok_or_else(invalid_counters)
}

fn page_bytes() -> Result<u64, PlatformError> {
    // SAFETY: sysconf takes a constant and does not access caller memory.
    let bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(bytes)
        .ok()
        .filter(|&bytes| bytes > 0)
        .ok_or_else(invalid_counters)
}

fn memory_total() -> Result<u64, PlatformError> {
    let mut bytes = 0_u64;
    let mut length = size_of::<u64>();
    // SAFETY: the name is NUL-terminated and bytes holds length bytes; the call only reads sysctl.
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return Err(PlatformError::io(
            "read the machine's memory size",
            io::Error::last_os_error(),
        ));
    }
    if length != size_of::<u64>() || bytes == 0 {
        return Err(invalid_counters());
    }
    Ok(bytes)
}

fn load_hundredths() -> Result<u32, PlatformError> {
    let mut load = [0_f64; 1];
    // SAFETY: load holds the one element asked for.
    let read = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    let load = load[0];
    if read != 1 || !load.is_finite() || load < 0.0 {
        return Err(invalid_counters());
    }
    Ok((load * 100.0).round() as u32)
}

/// CPU time in nanoseconds and resident bytes of one process.
struct Usage {
    cpu_nanoseconds: u64,
    resident_bytes: u64,
}

/// None for a process that ended or belongs to another user or the system.
fn usage(pid: u32) -> io::Result<Option<Usage>> {
    let pid = positive_pid(pid)?;
    let mut info = MaybeUninit::<libc::rusage_info_v2>::uninit();
    // SAFETY: info has room for the RUSAGE_INFO_V2 structure that the flavor names.
    let result =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast()) };
    if result != 0 {
        let error = io::Error::last_os_error();
        return if gone(&error) || error.raw_os_error() == Some(libc::EPERM) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    // SAFETY: the call succeeded and wrote the whole structure.
    let info = unsafe { info.assume_init() };
    Ok(Some(Usage {
        cpu_nanoseconds: mach_nanoseconds(
            info.ri_user_time.saturating_add(info.ri_system_time),
            timebase(),
        ),
        resident_bytes: info.ri_resident_size,
    }))
}

fn incomplete_snapshot() -> PlatformError {
    PlatformError::io(
        "read process load",
        io::Error::other("incomplete process snapshot"),
    )
}

fn sample_processes(
    boot: &BootId,
    trees: &[RecordedTree],
    previous: Option<&ProcessTicks>,
    core_pid: u32,
    desktop_exe: Option<&Path>,
) -> Result<ProcessSample, PlatformError> {
    let deadline = Instant::now() + SAMPLE_BOUND;
    let snapshot = libproc::snapshot(Instant::now() + SAMPLE_BOUND / 2);
    if !snapshot.finished {
        return Err(incomplete_snapshot());
    }
    let stats: HashMap<u32, ProcInfo> = snapshot
        .processes
        .into_iter()
        .map(|info| (info.pid, info))
        .collect();
    let exact_for = |tree: &RecordedTree| -> HashSet<u32> {
        std::iter::once(&tree.root)
            .chain(&tree.members)
            .filter(|identity| {
                identity.boot == boot.as_str()
                    && stats.get(&identity.pid).is_some_and(|info| {
                        info.alive && identity.started.parse() == Ok(info.started)
                    })
            })
            .map(|identity| identity.pid)
            .collect()
    };
    let exact: Vec<_> = trees.iter().map(exact_for).collect();
    // Recorded identities take precedence over inferred membership, and a process counts for one
    // terminal only, as on Linux.
    let mut recorded = HashMap::new();
    for (index, exact) in exact.iter().enumerate() {
        for pid in exact {
            recorded.entry(*pid).or_insert(index);
        }
    }
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for info in stats.values() {
        children.entry(info.parent).or_default().push(info.pid);
    }
    let mut owners = recorded.clone();
    for (index, (tree, mut exact)) in trees.iter().zip(exact).enumerate() {
        if Instant::now() >= deadline {
            return Err(incomplete_snapshot());
        }
        if tree.root.boot != boot.as_str() {
            continue;
        }
        let Ok(start) = tree.root.started.parse::<u128>() else {
            continue;
        };
        exact.retain(|pid| recorded.get(pid) == Some(&index));
        if let Containment::Session { sid, .. } = &tree.containment
            && !exact.is_empty()
            && stats.get(sid).is_none_or(|info| info.started == start)
        {
            let members = session_members(&stats, &children, *sid, start, exact, deadline, |pid| {
                recorded.get(&pid).is_none_or(|owner| *owner == index)
            })
            .ok_or_else(incomplete_snapshot)?;
            for pid in members {
                owners.entry(pid).or_insert(index);
            }
        }
    }

    // SAFETY: getuid has no failure and no memory effects.
    let own_uid = unsafe { libc::getuid() };
    let mut sample = ProcessSample {
        ticks: ProcessTicks::with_capacity(stats.len()),
        trees: trees.iter().map(|_| ProcessCounters::default()).collect(),
        adehq: ProcessCounters::default(),
        other: ProcessCounters::default(),
        project_memory: crate::ProjectMemorySample::Resident,
    };
    // A pid of the snapshot names the same process here unless that process ended and its pid came
    // back within this sample. Darwin hands out pids in sequence up to 99,999, so that takes a
    // full cycle of new processes.
    for info in stats.values().filter(|info| info.alive) {
        if Instant::now() >= deadline {
            return Err(incomplete_snapshot());
        }
        let Ok(start) = u64::try_from(info.started) else {
            continue;
        };
        let Some(usage) =
            usage(info.pid).map_err(|error| PlatformError::io("read process load", error))?
        else {
            continue;
        };
        let key = (info.pid, start);
        let cpu_ticks = previous
            .and_then(|before| before.get(&key))
            .map_or(0, |before| usage.cpu_nanoseconds.saturating_sub(*before));
        sample.ticks.insert(key, usage.cpu_nanoseconds);
        let owner = owners.get(&info.pid);
        let load = if info.pid == core_pid
            || (owner.is_none()
                && info.uid == own_uid
                && desktop_exe.is_some_and(|exe| info.executable().as_deref() == Some(exe)))
        {
            &mut sample.adehq
        } else if let Some(index) = owner {
            &mut sample.trees[*index]
        } else {
            &mut sample.other
        };
        *load += ProcessCounters {
            cpu_ticks,
            rss_bytes: usage.resident_bytes,
            count: 1,
        };
    }
    Ok(sample)
}

/// The live processes of session `sid` started no earlier than its root, with their descendants,
/// beside the recorded ones in `selected`: a session tree's rule on Linux. None past the deadline.
fn session_members(
    stats: &HashMap<u32, ProcInfo>,
    children: &HashMap<u32, Vec<u32>>,
    sid: u32,
    start: u128,
    mut selected: HashSet<u32>,
    deadline: Instant,
    includes: impl Fn(u32) -> bool,
) -> Option<HashSet<u32>> {
    let candidate = |info: &ProcInfo| info.alive && info.started >= start && includes(info.pid);
    for info in stats.values().filter(|info| candidate(info)) {
        if Instant::now() >= deadline {
            return None;
        }
        if info.pid == sid || info.in_session(sid) {
            selected.insert(info.pid);
        }
    }
    let mut queue: Vec<_> = selected.iter().copied().collect();
    while let Some(pid) = queue.pop() {
        for child in children.get(&pid).into_iter().flatten() {
            if stats.get(child).is_some_and(candidate) && selected.insert(*child) {
                queue.push(*child);
            }
        }
    }
    Some(selected)
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    use super::*;
    use crate::ProcessIdentity;

    /// A shell that leads its own session and runs `script`; the whole session dies with it.
    struct Session(Child);

    impl Session {
        fn start(script: &str) -> Self {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]).stdout(Stdio::null());
            // SAFETY: setsid is async-signal-safe and touches no memory of the parent.
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                });
            }
            Self(command.spawn().expect("start the session"))
        }

        fn record(&self, boot: &BootId) -> RecordedTree {
            let root = ProcInfo::read(self.0.id()).expect("read the session's root");
            RecordedTree {
                tag: "load:1".into(),
                containment: Containment::Session {
                    sid: root.pid,
                    tty: None,
                },
                root: root.identity(boot),
                members: Vec::new(),
            }
        }

        fn alive_members(&self) -> usize {
            libproc::snapshot(Instant::now() + SAMPLE_BOUND)
                .processes
                .iter()
                .filter(|info| {
                    info.alive && (info.pid == self.0.id() || info.in_session(self.0.id()))
                })
                .count()
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: kill takes plain integers; the negative pid names the session's group.
            unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.0.wait();
        }
    }

    fn spin(duration: Duration) {
        let started = Instant::now();
        let mut value = 0_u64;
        while started.elapsed() < duration {
            value = std::hint::black_box(value.wrapping_mul(31).wrapping_add(7));
        }
    }

    fn sysctl(name: &str) -> String {
        let output = Command::new("/usr/sbin/sysctl")
            .args(["-n", name])
            .output()
            .expect("run sysctl");
        String::from_utf8(output.stdout).expect("sysctl prints text")
    }

    /// The one-minute load average as `sysctl` prints it, in hundredths.
    fn load_average_hundredths() -> i64 {
        let reported: f64 = sysctl("vm.loadavg")
            .trim_matches(|character: char| {
                character == '{' || character == '}' || character.is_whitespace()
            })
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        (reported * 100.0).round() as i64
    }

    fn wait_for(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "the condition did not come in time"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn host_ticks_carry_on_past_a_counter_wrap() {
        let mut ticks = WideTicks::default();
        let first = ticks.advance([u32::MAX - 5, 10, u32::MAX, 0]);
        let second = ticks.advance([4, 30, 9, 0]);
        assert_eq!(second[0] - first[0], 10);
        assert_eq!(second[1] - first[1], 20);
        assert_eq!(second[2] - first[2], 10);
        assert_eq!(second[3], 0);
    }

    #[test]
    fn cpu_counters_are_nanoseconds_of_every_state_and_of_idle() {
        let counters = cpu_counters([100, 50, 800, 50], 10_000_000).unwrap();
        assert_eq!(counters.total, 10_000_000_000);
        assert_eq!(counters.idle, 8_000_000_000);
    }

    #[test]
    fn memory_used_is_app_wired_and_compressed_pages() {
        // SAFETY: vm_statistics64 holds only integers, for which zero is valid.
        let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        stats.internal_page_count = 100;
        stats.purgeable_count = 10;
        stats.wire_count = 20;
        stats.compressor_page_count = 5;
        stats.external_page_count = 1_000;
        stats.free_count = 1_000;
        assert_eq!(memory_used(&stats, 16_384), Some(115 * 16_384));
    }

    #[test]
    fn mach_time_turns_into_nanoseconds_by_the_timebase() {
        assert_eq!(mach_nanoseconds(24, (125, 3)), 1_000);
        assert_eq!(mach_nanoseconds(1_000, (1, 1)), 1_000);
        assert_eq!(mach_nanoseconds(u64::MAX, (125, 3)), u64::MAX);
    }

    #[test]
    fn machine_counters_agree_with_sysctl_and_follow_a_busy_thread() {
        let source = MacMachineLoad::default();
        let root = std::env::temp_dir();
        let first = source.read(&root).unwrap();
        let started = Instant::now();
        spin(Duration::from_millis(400));
        // The kernel refreshes the load average every few seconds, so it can change during the read.
        let load_before = load_average_hundredths();
        let second = source.read(&root).unwrap();
        let elapsed = u64::try_from(started.elapsed().as_nanos()).unwrap();
        let load_after = load_average_hundredths();

        let memory: u64 = sysctl("hw.memsize").trim().parse().unwrap();
        assert_eq!(second.ram_total_bytes, memory);
        assert!(second.ram_used_bytes > 0 && second.ram_used_bytes <= memory);
        assert!(second.disk_total_bytes > 0);
        assert!(second.disk_available_bytes <= second.disk_total_bytes);
        let logical: u64 = sysctl("hw.logicalcpu").trim().parse().unwrap();
        let machine = second.cpu.total - first.cpu.total;
        assert!(
            machine >= logical * elapsed / 2 && machine <= logical * elapsed * 2,
            "{machine} ns of CPU over {elapsed} ns on {logical} CPUs"
        );
        assert!(second.cpu.percent_since(&first.cpu).is_some());
        let load = i64::from(second.load_1m_hundredths);
        assert!(
            [load_before, load_after]
                .iter()
                .any(|reported| (load - reported).abs() <= 1),
            "load {load} against sysctl {load_before} before and {load_after} after"
        );
    }

    #[test]
    fn a_session_tree_carries_the_cpu_and_memory_of_its_children() {
        let source = MacMachineLoad::default();
        let boot = libproc::boot_id();
        let session = Session::start("yes > /dev/null & yes > /dev/null & wait");
        let _outsider = Session::start("exec yes > /dev/null");
        wait_for(|| session.alive_members() == 3);
        let record = session.record(&boot);

        // The two reads lie inside this window, so the spinners ran for no longer than it.
        let window = Instant::now();
        let first = source
            .read_processes(&boot, std::slice::from_ref(&record), None)
            .unwrap();
        assert_eq!(first.trees[0].count, 3);
        assert_eq!(first.trees[0].cpu_ticks, 0);
        let started = Instant::now();
        std::thread::sleep(Duration::from_millis(600));
        let second = source
            .read_processes(&boot, &[record], Some(&first.ticks))
            .unwrap();
        let elapsed = u64::try_from(started.elapsed().as_nanos()).unwrap();
        let window = u64::try_from(window.elapsed().as_nanos()).unwrap();

        let tree = &second.trees[0];
        assert_eq!(tree.count, 3, "the outsider's session stays out");
        assert!(
            tree.cpu_ticks >= elapsed / 2,
            "two spinners used {} ns over {elapsed} ns",
            tree.cpu_ticks
        );
        // Two spinners take at most two CPUs; a quarter more leaves room for the shell and the clock.
        assert!(
            tree.cpu_ticks <= window * 5 / 2,
            "two spinners used {} ns, more than two CPUs over {window} ns",
            tree.cpu_ticks
        );
        assert!(tree.rss_bytes > 0);
        assert!(second.adehq.count >= 1, "this process stands for the core");
        assert!(second.other.count >= 1);
    }

    #[test]
    fn a_tree_whose_root_is_another_process_counts_nothing() {
        let source = MacMachineLoad::default();
        let boot = libproc::boot_id();
        let session = Session::start("yes > /dev/null & wait");
        wait_for(|| session.alive_members() == 2);
        let mut record = session.record(&boot);
        let started: u128 = record.root.started.parse().unwrap();
        record.root = ProcessIdentity {
            started: (started + 1).to_string(),
            ..record.root
        };

        let sample = source.read_processes(&boot, &[record], None).unwrap();
        assert_eq!(sample.trees[0].count, 0);
        assert_eq!(sample.trees[0].rss_bytes, 0);
    }
}
