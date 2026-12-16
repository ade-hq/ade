//! Windows Job Objects (contract 1.5.1): one unnamed job per terminal or piped child, attached at
//! creation, with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and no breakaway. Only the core holds it.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::OwnedHandle;
use std::time::Instant;

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};

use super::win::{check, is_code, owned, raw};

pub(super) struct Job(OwnedHandle);

impl Job {
    pub(super) fn new() -> io::Result<Job> {
        // SAFETY: an unnamed job with default, non-inheritable security; checked below.
        let job = owned(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) })?;
        // SAFETY: an all-zero limit structure is valid; only the one flag is set.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure and its size match the information class.
        check(unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectExtendedLimitInformation,
                &limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })?;
        Ok(Job(job))
    }

    pub(super) fn raw(&self) -> HANDLE {
        raw(&self.0)
    }

    /// `TerminateJobObject(job, code)`: every process in the job ends with `code`.
    pub(super) fn terminate(&self, code: u32) -> io::Result<()> {
        // SAFETY: a valid job handle.
        check(unsafe { TerminateJobObject(self.raw(), code) })
    }

    /// `ActiveProcesses` of the job's accounting.
    pub(super) fn active(&self) -> io::Result<u32> {
        // SAFETY: an all-zero accounting structure is a valid output buffer.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer and its size match the information class.
        check(unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectBasicAccountingInformation,
                &mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION as *mut c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        })?;
        Ok(info.ActiveProcesses)
    }

    /// The process ids in the job, retried with a larger buffer until the list is whole or the
    /// deadline passes; the flag says whether it is whole.
    pub(super) fn pids(&self, deadline: Instant) -> io::Result<(Vec<u32>, bool)> {
        let word = std::mem::size_of::<usize>();
        let header =
            std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList).div_ceil(word);
        let mut capacity = 64usize;
        loop {
            let mut buffer = vec![0usize; header + capacity];
            // SAFETY: the buffer is usize-aligned and as large as the length passed.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.raw(),
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr() as *mut c_void,
                    (buffer.len() * word) as u32,
                    std::ptr::null_mut(),
                )
            };
            // SAFETY: the buffer starts with the list's header, filled by the call.
            let list = unsafe { &*(buffer.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST) };
            let (assigned, listed) = (
                list.NumberOfAssignedProcesses as usize,
                list.NumberOfProcessIdsInList as usize,
            );
            if ok == 0 {
                let error = io::Error::last_os_error();
                if !is_code(&error, ERROR_MORE_DATA) {
                    return Err(error);
                }
            }
            let whole = ok != 0 && listed >= assigned;
            if !whole && Instant::now() < deadline {
                capacity = capacity.max(assigned) * 2;
                continue;
            }
            let listed = listed.min(capacity);
            let pids = buffer[header..header + listed]
                .iter()
                .filter_map(|&pid| u32::try_from(pid).ok())
                .collect();
            return Ok((pids, whole));
        }
    }
}
