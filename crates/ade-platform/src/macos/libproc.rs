//! Darwin process identity and snapshots (contract 1.3 and 1.5).
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::unix::process::cvt;
use crate::{BootId, ProcessFacts, ProcessIdentity};

#[derive(Clone, Copy)]
pub(super) struct ProcInfo {
    pub(super) pid: u32,
    pub(super) uid: u32,
    pub(super) parent: u32,
    pub(super) group: u32,
    pub(super) tty: Option<u64>,
    pub(super) foreground: u32,
    pub(super) started: u128,
    pub(super) alive: bool,
}

impl ProcInfo {
    pub(super) fn executable(self) -> Option<PathBuf> {
        let mut path = vec![0; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the buffer is writable for the length passed to libproc.
        let written = unsafe {
            libc::proc_pidpath(
                positive_pid(self.pid).ok()?,
                path.as_mut_ptr().cast(),
                path.len() as u32,
            )
        };
        (written > 0).then_some(())?;
        path.truncate(path.iter().position(|&byte| byte == 0)?);
        Some(std::ffi::OsString::from_vec(path).into())
    }

    pub(super) fn cwd(self) -> Option<PathBuf> {
        let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::uninit();
        let size = size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        // SAFETY: libproc writes at most size bytes. A full reply initializes info.
        let written = unsafe {
            libc::proc_pidinfo(
                positive_pid(self.pid).ok()?,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written != size {
            return None;
        }
        // SAFETY: the complete structure was written.
        let info = unsafe { info.assume_init() };
        let path: Vec<u8> = info
            .pvi_cdir
            .vip_path
            .iter()
            .flatten()
            .take_while(|&&byte| byte != 0)
            .map(|&byte| byte as u8)
            .collect();
        (!path.is_empty()).then(|| std::ffi::OsString::from_vec(path).into())
    }

    pub(super) fn read(pid: u32) -> io::Result<Self> {
        let pid = positive_pid(pid)?;
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: libproc writes at most size bytes into info. A nonzero argument includes
        // unreaped children, whose identity is needed when they exit before spawn returns.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                1,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written == 0 {
            return Err(io::Error::last_os_error());
        }
        if written != size {
            return Err(io::Error::other("short PROC_PIDTBSDINFO"));
        }
        // SAFETY: proc_pidinfo returned the size of the full structure.
        let info = unsafe { info.assume_init() };
        Ok(Self {
            pid: info.pbi_pid,
            uid: info.pbi_uid,
            parent: info.pbi_ppid,
            group: info.pbi_pgid,
            tty: (info.e_tdev != u32::MAX).then_some(u64::from(info.e_tdev)),
            foreground: info.e_tpgid,
            started: u128::from(info.pbi_start_tvsec) * 1_000_000
                + u128::from(info.pbi_start_tvusec),
            alive: info.pbi_status != libc::SZOMB,
        })
    }

    pub(super) fn identity(self, boot: &BootId) -> ProcessIdentity {
        ProcessIdentity {
            pid: self.pid,
            started: self.started.to_string(),
            boot: boot.as_str().into(),
        }
    }

    pub(super) fn in_session(self, sid: u32) -> bool {
        // SAFETY: self.pid came from proc_pidinfo and getsid has no memory effects.
        unsafe { libc::getsid(self.pid as libc::pid_t) == sid as libc::pid_t }
    }
}

pub(super) fn positive_pid(pid: u32) -> io::Result<libc::pid_t> {
    libc::pid_t::try_from(pid)
        .ok()
        .filter(|&pid| pid > 0)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
}

pub(super) fn gone(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ESRCH)
}

pub(crate) fn process_facts(pid: u32) -> Option<ProcessFacts> {
    let info = ProcInfo::read(pid).ok()?;
    Some(ProcessFacts {
        parent: info.parent,
        start: u64::try_from(info.started).ok()?,
    })
}

pub(crate) fn process_runs(pid: u32, start: u64) -> bool {
    ProcInfo::read(pid).is_ok_and(|info| info.alive && info.started == u128::from(start))
}

pub(crate) fn process_program(pid: u32) -> Option<PathBuf> {
    ProcInfo::read(pid)
        .ok()
        .filter(|info| info.alive)?
        .executable()
}

/// False when either file cannot be read.
pub(crate) fn is_same_file(first: &Path, second: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .map(|meta| (meta.dev(), meta.ino()))
    };
    id(first).is_some_and(|first| id(second) == Some(first))
}

pub(crate) fn process_children(pid: u32) -> Vec<u32> {
    let Ok(parent) = positive_pid(pid) else {
        return Vec::new();
    };
    let mut children: Vec<libc::pid_t> = vec![0; 32];
    loop {
        let bytes = size_of_val(children.as_slice()) as libc::c_int;
        // SAFETY: children owns bytes of writable storage. The function returns a count of pids,
        // and 0 for an error too.
        let count =
            unsafe { libc::proc_listchildpids(parent, children.as_mut_ptr().cast(), bytes) };
        let count = usize::try_from(count).unwrap_or(0);
        if count < children.len() {
            children.truncate(count);
            children.sort_unstable();
            return children
                .into_iter()
                .filter_map(|pid| u32::try_from(pid).ok())
                .collect();
        }
        children.resize(children.len() * 2, 0);
    }
}

pub(super) struct Snapshot {
    pub(super) processes: Vec<ProcInfo>,
    pub(super) finished: bool,
}

pub(super) fn snapshot(deadline: Instant) -> Snapshot {
    let mut snapshot = Snapshot {
        processes: Vec::new(),
        finished: false,
    };
    let Ok(pids) = all_pids(deadline) else {
        return snapshot;
    };
    let mut had_error = false;
    for pid in pids.into_iter().filter(|&pid| pid > 0) {
        if Instant::now() >= deadline {
            return snapshot;
        }
        match ProcInfo::read(pid as u32) {
            Ok(info) => snapshot.processes.push(info),
            Err(error) if gone(&error) || error.kind() == io::ErrorKind::PermissionDenied => {}
            Err(_) => had_error = true,
        }
    }
    snapshot.finished = !had_error;
    snapshot
}

pub(super) fn all_pids(deadline: Instant) -> io::Result<Vec<libc::pid_t>> {
    // SAFETY: null and zero ask for the buffer size in pid slots.
    let estimate = cvt(unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) })? as usize;
    let mut slots = estimate + 32;
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        let bytes =
            libc::c_int::try_from(slots * size_of::<libc::pid_t>()).map_err(io::Error::other)?;
        let mut pids = vec![0; slots];
        // SAFETY: pids owns bytes of writable storage. The function returns a count of pids.
        let count =
            cvt(unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) })? as usize;
        if count == 0 {
            return Err(io::Error::last_os_error());
        }
        if count < slots {
            pids.truncate(count);
            return Ok(pids);
        }
        slots *= 2;
    }
}

pub(super) fn boot_id() -> BootId {
    let mut bytes = [0u8; 64];
    let mut len = bytes.len();
    // SAFETY: the name is NUL-terminated, bytes can hold len bytes, and this call only reads sysctl.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return BootId::Unknown;
    }
    bytes
        .get(..len)
        .and_then(|bytes| std::ffi::CStr::from_bytes_with_nul(bytes).ok())
        .and_then(|id| id.to_str().ok())
        .map_or(BootId::Unknown, BootId::parse)
}
