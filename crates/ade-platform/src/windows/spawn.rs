//! Windows `CreateProcessW` with an attribute list, and the spawn lock (contract section 0, 1.5).
//! Every child starts inside its job (`PROC_THREAD_ATTRIBUTE_JOB_LIST`), so nothing it starts can
//! run outside the job, even for a moment.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::OwnedHandle;
use std::sync::{Mutex, MutexGuard};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::Globalization::{CSTR_LESS_THAN, CompareStringOrdinal};
use windows_sys::Win32::System::Console::{HPCON, SetConsoleCtrlHandler};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_CREATION_FLAGS,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute,
};

use super::job::Job;
use super::win::{check, is_code, owned, raw, spawn_error, units, wide_path};
use crate::portable::win_cmdline;
use crate::{LaunchSpec, PlatformError};

/// Held around every launch that marks handles inheritable (section 0).
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// The child's standard handles.
pub(super) enum ChildStdio {
    /// A pseudoconsole: the child's console comes from it and it inherits no handle.
    Console(HPCON),
    /// Exactly these three handles, inherited through `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`.
    Pipes([HANDLE; 3]),
}

/// A started child: its process handle and id. The primary thread handle is already closed.
pub(super) struct Started {
    pub(super) process: OwnedHandle,
    pub(super) pid: u32,
}

/// `<system directory>\cmd.exe`, read from the OS rather than `%ComSpec%`, which a parent can set.
fn cmd_exe() -> io::Result<Vec<u16>> {
    system_file("cmd.exe")
}

/// `<system directory>\<name>`, without a terminating NUL.
pub(super) fn system_file(name: &str) -> io::Result<Vec<u16>> {
    let mut buffer = vec![0u16; 512];
    // SAFETY: the buffer holds the length passed.
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    buffer.truncate(len);
    buffer.push(u16::from(b'\\'));
    buffer.extend(name.encode_utf16());
    Ok(buffer)
}

/// The environment block: `NAME=VALUE` entries sorted by name without regard to case, as
/// `CreateProcessW` asks, each NUL-terminated, and one more NUL.
fn environment_block(spec: &LaunchSpec) -> Result<Vec<u16>, PlatformError> {
    let mut entries = Vec::new();
    for (name, value) in spec.env.iter() {
        let name = units(name);
        let value = units(value);
        let equals = u16::from(b'=');
        if name.is_empty() || name.contains(&0) || value.contains(&0) || name[1..].contains(&equals)
        {
            return Err(PlatformError::InvalidInput {
                what: "environment",
                reason: "a variable name is empty or holds `=` or NUL, or a value holds NUL".into(),
            });
        }
        entries.push((name, value));
    }
    entries.sort_by(|(a, _), (b, _)| {
        // SAFETY: both slices are valid for their lengths.
        let order = unsafe {
            CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
        };
        match order {
            CSTR_LESS_THAN => std::cmp::Ordering::Less,
            0 | 2 => std::cmp::Ordering::Equal,
            _ => std::cmp::Ordering::Greater,
        }
    });
    let mut block = Vec::new();
    for (name, value) in entries {
        block.extend_from_slice(&name);
        block.push(u16::from(b'='));
        block.extend_from_slice(&value);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// An initialized `PROC_THREAD_ATTRIBUTE_LIST`, deleted on drop.
struct Attributes {
    buffer: Vec<u64>,
}

impl Attributes {
    fn new(count: u32) -> io::Result<Attributes> {
        let mut size = 0usize;
        // SAFETY: a size query; it fails with ERROR_INSUFFICIENT_BUFFER and sets `size`.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size) };
        let mut buffer = vec![0u64; size.div_ceil(8).max(1)];
        // SAFETY: the buffer holds `size` bytes, 8-aligned.
        check(unsafe {
            InitializeProcThreadAttributeList(
                buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST,
                count,
                0,
                &mut size,
            )
        })?;
        Ok(Attributes { buffer })
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }

    /// # Safety
    /// `value` stays valid and unchanged until the list is dropped.
    unsafe fn set(&mut self, attribute: u32, value: *const c_void, size: usize) -> io::Result<()> {
        // SAFETY: the caller keeps `value` alive; the list was initialized with room for it.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.list(),
                0,
                attribute as usize,
                value,
                size,
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: an initialized list, deleted once.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// Marks handles inheritable while it lives; clears the flag again on drop.
struct Inheritable<'a>(&'a [HANDLE]);

impl<'a> Inheritable<'a> {
    fn mark(handles: &'a [HANDLE]) -> io::Result<Inheritable<'a>> {
        for (index, &handle) in handles.iter().enumerate() {
            // SAFETY: handles the caller owns and keeps open.
            if let Err(error) = check(unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
            }) {
                drop(Inheritable(&handles[..index]));
                return Err(error);
            }
        }
        Ok(Inheritable(handles))
    }
}

impl Drop for Inheritable<'_> {
    fn drop(&mut self) {
        for &handle in self.0 {
            // SAFETY: as in `mark`.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// `spec` as `CreateProcessW` takes it, each string NUL-terminated.
struct Launch {
    application: Vec<u16>,
    command_line: Vec<u16>,
    environment: Vec<u16>,
    cwd: Vec<u16>,
}

fn prepare(spec: &LaunchSpec) -> Result<Launch, PlatformError> {
    match std::fs::metadata(&spec.cwd) {
        Ok(meta) if meta.is_dir() => {}
        _ => {
            return Err(PlatformError::NotFound {
                what: "working directory",
                detail: spec.cwd.display().to_string(),
            });
        }
    }
    let program = units(spec.program.as_os_str());
    let args: Vec<Vec<u16>> = spec.args.iter().map(|arg| units(arg)).collect();
    let refs: Vec<&[u16]> = args.iter().map(Vec::as_slice).collect();
    let cmd = cmd_exe().map_err(|e| PlatformError::io("find cmd.exe", e))?;
    let line = win_cmdline::command_line(&program, &refs, &cmd)?;
    let mut application = line.application;
    application.push(0);
    let mut command_line = line.line;
    command_line.push(0);
    Ok(Launch {
        application,
        command_line,
        environment: environment_block(spec)?,
        cwd: wide_path(&spec.cwd),
    })
}

/// Held by a launch elsewhere that passes on every inheritable handle, as `std::process` does.
pub(super) fn spawn_lock() -> MutexGuard<'static, ()> {
    SPAWN_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether `process` is in any job.
fn in_a_job(process: HANDLE) -> io::Result<bool> {
    let mut inside = 0;
    // SAFETY: a process handle with query access; a null job asks about every job.
    check(unsafe { IsProcessInJob(process, std::ptr::null_mut(), &mut inside) })?;
    Ok(inside != 0)
}

/// Starts `spec` without a console and outside every job, so it outlives this process (3.3); it
/// inherits exactly `stdio`, three different handles. None when this process's job lets no child out.
pub(super) fn create_detached(
    spec: &LaunchSpec,
    stdio: [HANDLE; 3],
) -> Result<Option<Started>, PlatformError> {
    let mut launch = prepare(spec)?;
    // SAFETY: the pseudo handle of this process needs no closing.
    let confined = in_a_job(unsafe { GetCurrentProcess() })
        .map_err(|e| PlatformError::io("check this process's job", e))?;
    // A job that lets children out silently refuses the explicit flag, so both are tried.
    let attempts: &[PROCESS_CREATION_FLAGS] = if confined {
        &[CREATE_BREAKAWAY_FROM_JOB, 0]
    } else {
        &[0]
    };
    for &breakaway in attempts {
        let info = match create_suspended(&mut launch, &stdio, breakaway) {
            Ok(info) => info,
            Err(e) if breakaway != 0 && is_code(&e, ERROR_ACCESS_DENIED) => continue,
            Err(e) => return Err(spawn_error("start process", e)),
        };
        // SAFETY: CreateProcessW returned both handles to us.
        let (process, thread) = (owned(info.hProcess), owned(info.hThread));
        let process = process.map_err(|e| PlatformError::io("own the process handle", e))?;
        let resumed = (|| {
            let thread = thread?;
            if in_a_job(raw(&process))? {
                return Ok(false);
            }
            // SAFETY: the suspended primary thread of the process created above.
            if unsafe { ResumeThread(raw(&thread)) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(true)
        })();
        if matches!(resumed, Ok(true)) {
            return Ok(Some(Started {
                process,
                pid: info.dwProcessId,
            }));
        }
        // It has run nothing yet.
        // SAFETY: the process created above.
        unsafe { TerminateProcess(raw(&process), 1) };
        resumed.map_err(|e| PlatformError::io("release the detached process", e))?;
    }
    Ok(None)
}

fn create_suspended(
    launch: &mut Launch,
    stdio: &[HANDLE; 3],
    breakaway: PROCESS_CREATION_FLAGS,
) -> io::Result<PROCESS_INFORMATION> {
    let mut attributes = Attributes::new(1)?;
    // SAFETY: `stdio` outlives the list, past CreateProcessW.
    unsafe {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            stdio.as_ptr() as *const c_void,
            std::mem::size_of_val(stdio),
        )
    }?;
    // SAFETY: an all-zero STARTUPINFOEXW is valid; the fields set below complete it.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = *stdio;
    startup.lpAttributeList = attributes.list();
    // SAFETY: an all-zero PROCESS_INFORMATION is a valid output buffer.
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let _lock = spawn_lock();
    let _inheritable = Inheritable::mark(stdio)?;
    // SAFETY: every pointer is NUL-terminated or a valid structure that outlives the call; the
    // command line buffer is writable, as CreateProcessW requires.
    check(unsafe {
        CreateProcessW(
            launch.application.as_ptr(),
            launch.command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_SUSPENDED
                | DETACHED_PROCESS
                | CREATE_NEW_PROCESS_GROUP
                | breakaway,
            launch.environment.as_ptr() as *const c_void,
            launch.cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    })?;
    Ok(info)
}

/// Starts `spec` inside `job` with `stdio`. The caller has checked `spec`.
pub(super) fn create(
    spec: &LaunchSpec,
    job: &Job,
    stdio: ChildStdio,
) -> Result<Started, PlatformError> {
    let Launch {
        application,
        mut command_line,
        environment,
        cwd,
    } = prepare(spec)?;
    let jobs = [job.raw()];
    let mut attributes =
        Attributes::new(2).map_err(|e| PlatformError::io("create the attribute list", e))?;
    // SAFETY: an all-zero STARTUPINFOEXW is valid; the fields set below complete it.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    let mut flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT;
    let inherit;
    let handles: [HANDLE; 3];
    match stdio {
        ChildStdio::Console(console) => {
            // No handle from ADE: invalid standard handles keep a parent whose own are redirected
            // from leaking them, and the console attach gives the child the pseudoconsole's.
            startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
            startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
            startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
            // SAFETY: the pseudoconsole attribute takes the HPCON value itself, which lives on.
            unsafe {
                attributes.set(
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    console as *const c_void,
                    std::mem::size_of::<HPCON>(),
                )
            }
            .map_err(|e| PlatformError::io("attach the pseudoconsole", e))?;
            inherit = 0;
            handles = [std::ptr::null_mut(); 3];
            // A child inherits its creator's "ignore Ctrl+C" state, and a process in that state
            // runs no handler for the CTRL_C_EVENT the console raises for 0x03. Microsoft:
            // https://learn.microsoft.com/en-us/windows/console/setconsolectrlhandler. This
            // process can be in it without asking: the MSYS2 runtime behind Git Bash sets it before
            // it starts a native program when it has no controlling terminal, and
            // CREATE_NEW_PROCESS_GROUP sets it for the new process. `interrupt_foreground` is the
            // byte 0x03 (1.6), so the state is cleared before every terminal child. The change
            // holds for this process too: a Ctrl+C of its own console, if it has one, then reaches
            // it as it would any console program. A failed call leaves the state as it was and
            // does not stop the spawn.
            // SAFETY: no handler routine is passed; the call only clears this process's flag.
            unsafe {
                SetConsoleCtrlHandler(None, 0);
            }
        }
        ChildStdio::Pipes(three) => {
            handles = three;
            startup.StartupInfo.hStdInput = three[0];
            startup.StartupInfo.hStdOutput = three[1];
            startup.StartupInfo.hStdError = three[2];
            // SAFETY: `handles` lives until the end of this function, past CreateProcessW.
            unsafe {
                attributes.set(
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    handles.as_ptr() as *const c_void,
                    std::mem::size_of_val(&handles),
                )
            }
            .map_err(|e| PlatformError::io("list the inherited handles", e))?;
            flags |= CREATE_NO_WINDOW;
            inherit = 1;
        }
    }
    // SAFETY: `jobs` lives until the end of this function, past CreateProcessW.
    unsafe {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_JOB_LIST,
            jobs.as_ptr() as *const c_void,
            std::mem::size_of_val(&jobs),
        )
    }
    .map_err(|e| PlatformError::io("attach the job", e))?;
    startup.lpAttributeList = attributes.list();

    // SAFETY: an all-zero PROCESS_INFORMATION is a valid output buffer.
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let created = {
        let _lock = spawn_lock();
        let _inheritable = if inherit != 0 {
            Some(
                Inheritable::mark(&handles)
                    .map_err(|e| PlatformError::io("mark the child's handles", e))?,
            )
        } else {
            None
        };
        // SAFETY: every pointer is NUL-terminated or a valid structure that outlives the call;
        // the command line buffer is writable, as CreateProcessW requires.
        check(unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                inherit,
                flags,
                environment.as_ptr() as *const c_void,
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        })
    };
    created.map_err(|e| spawn_error("start process", e))?;
    // SAFETY: CreateProcessW returned these handles to us.
    let process =
        owned(info.hProcess).map_err(|e| PlatformError::io("own the process handle", e))?;
    drop(owned(info.hThread));
    Ok(Started {
        process,
        pid: info.dwProcessId,
    })
}
