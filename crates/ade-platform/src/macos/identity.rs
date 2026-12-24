//! Darwin process identity beyond `proc_bsdinfo` (control 3.3): the unique ids of a process and of
//! the process that started it, and the variables it was started with.

use std::ffi::OsString;
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStringExt;

use super::libproc::positive_pid;

/// `PROC_PIDUNIQIDENTIFIERINFO` of `<sys/proc_info.h>`.
const PROC_PIDUNIQIDENTIFIERINFO: libc::c_int = 17;

/// `struct proc_uniqidentifierinfo` of `<sys/proc_info.h>`.
#[repr(C)]
struct UniqueIdentifierInfo {
    _uuid: [u8; 16],
    unique_id: u64,
    starter_unique_id: u64,
    _id_version: i32,
    _original_starter_id_version: i32,
    _reserved: [u64; 2],
}

/// A process's `p_uniqueid` and `p_puniqueid`. Unlike pids, unique ids are not reused while the
/// machine runs. The starter's id stays when the starter ends and `launchd` adopts the process,
/// so it tells a process `launchd` started (the starter is `launchd`) from one it adopted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct UniqueIds {
    pub(super) own: u64,
    pub(super) starter: u64,
}

/// Blocking, one call. Readable for any process of any user. `None`: no such process, or the
/// read failed.
pub(super) fn unique_ids(pid: u32) -> Option<UniqueIds> {
    let pid = positive_pid(pid).ok()?;
    let mut info = MaybeUninit::<UniqueIdentifierInfo>::uninit();
    let size = size_of::<UniqueIdentifierInfo>() as libc::c_int;
    // SAFETY: libproc writes at most size bytes into info.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDUNIQIDENTIFIERINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the complete structure was written, and every bit pattern is valid for its fields.
    let info = unsafe { info.assume_init() };
    Some(UniqueIds {
        own: info.unique_id,
        starter: info.starter_unique_id,
    })
}

/// Blocking, two `sysctl` calls and up to `KERN_ARGMAX` bytes. The variables `pid` was started
/// with (`KERN_PROCARGS2`), each `NAME=value` split at its first `=`, in their order. A process
/// can change its own copy later; this is what the kernel kept from its exec. An Apple platform
/// program hides them: the read succeeds with none. `None`: no such process, a process of
/// another user, or a reply that does not parse.
pub(super) fn start_variables(pid: u32) -> Option<Vec<(OsString, OsString)>> {
    let pid = positive_pid(pid).ok()?;
    let mut most: libc::c_int = 0;
    let mut length = size_of::<libc::c_int>();
    let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: name holds two integers, and most has room for the length passed.
    let read = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            2,
            (&raw mut most).cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    let mut reply = vec![0_u8; usize::try_from(most).ok()?];
    let mut length = reply.len();
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: name holds three integers, and reply is writable for the length passed, which
    // the kernel lowers to what it wrote.
    let read = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            reply.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    reply.truncate(length);
    parse(&reply)
}

/// `KERN_PROCARGS2`: the argument count, the executable path, NUL padding, the arguments, then
/// the variables up to an empty string.
fn parse(reply: &[u8]) -> Option<Vec<(OsString, OsString)>> {
    let (count, rest) = reply.split_first_chunk::<4>()?;
    let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
    let mut at = rest.iter().position(|&byte| byte == 0)?;
    while rest.get(at) == Some(&0) {
        at += 1;
    }
    let mut next = || {
        let tail = rest.get(at..).filter(|tail| !tail.is_empty())?;
        let end = tail
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(tail.len());
        at += end + 1;
        Some(&tail[..end])
    };
    for _ in 0..count {
        next()?;
    }
    let mut variables = Vec::new();
    while let Some(entry) = next().filter(|entry| !entry.is_empty()) {
        if let Some(equals) = entry.iter().position(|&byte| byte == b'=') {
            variables.push((
                OsString::from_vec(entry[..equals].to_vec()),
                OsString::from_vec(entry[equals + 1..].to_vec()),
            ));
        }
    }
    Some(variables)
}
