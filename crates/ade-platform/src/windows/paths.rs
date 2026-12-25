//! Windows paths (contract section 4): known folders, owner-only directories and files through
//! their DACLs, file ids, and the write-through rename.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, GENERIC_READ, GENERIC_WRITE,
    HANDLE,
};
use windows_sys::Win32::Security::{CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, DELETE, FILE_ALL_ACCESS,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
    FileRenameInfo, FlushFileBuffers, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetVolumeInformationByHandleW, OPEN_EXISTING, READ_CONTROL, ReOpenFile,
    SetFileInformationByHandle, WRITE_DAC,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows_sys::core::GUID;

use super::security::{self, Allow, Descriptor, Sid};
use super::win::{check, from_wide_ptr, is_code, owned, raw, wide, wide_path};
use crate::portable::names;
use crate::portable::paths::PathStyle;
use crate::{
    AdeDirs, CanonicalPath, CaseSensitivity, EndpointAddress, FileId, LongPathSupport, NameProblem,
    NativeContext, Paths, PlatformError, Rendezvous,
};

/// Pipe names are limited to 256 characters (2.1).
const PIPE_NAME_MAX: usize = 256;

pub(crate) fn paths(ctx: &Arc<NativeContext>) -> Result<Arc<dyn Paths>, PlatformError> {
    let (home, dirs) = match &ctx.root_override {
        // Decision 27: tests write profiles under `<root>/home`.
        Some(root) => (
            root.join("home"),
            crate::portable::paths::override_dirs(root),
        ),
        None => {
            let base = known_folder(&FOLDERID_LocalAppData)?.join(names::PRODUCT_NAME);
            let dirs = AdeDirs {
                config: base.join("config"),
                state: base.join("state"),
                data: base.join("data"),
                cache: base.join("cache"),
                logs: base.join("logs"),
                runtime: base.join("run"),
            };
            (known_folder(&FOLDERID_Profile)?, dirs)
        }
    };
    let user = security::current_user().map_err(|e| PlatformError::io("read the user SID", e))?;
    let default_owner = security::current_default_owner()
        .map_err(|e| PlatformError::io("read the default owner", e))?;
    let system = Sid::system().map_err(|e| PlatformError::io("make the SYSTEM SID", e))?;
    let user_text = user
        .to_text()
        .map_err(|e| PlatformError::io("format the user SID", e))?;
    let pipe = ctx.suffixed(&format!("{}{user_text}", names::PIPE_PREFIX));
    let private = |inherit| {
        let flags = if inherit {
            OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
        } else {
            0
        };
        Descriptor::new(
            &user,
            &[
                Allow {
                    sid: &user,
                    mask: FILE_ALL_ACCESS,
                    flags,
                },
                Allow {
                    sid: &system,
                    mask: FILE_ALL_ACCESS,
                    flags,
                },
            ],
        )
        .map_err(|e| PlatformError::io("build the private descriptor", e))
    };
    Ok(Arc::new(WinPaths {
        home,
        dirs,
        pipe,
        private_dir: private(true)?,
        private_file: private(false)?,
        user,
        default_owner,
    }))
}

/// `SHGetKnownFolderPath`, not the environment, which a parent process can change (4.2).
pub(super) fn known_folder(id: &GUID) -> Result<PathBuf, PlatformError> {
    let mut path = std::ptr::null_mut();
    // SAFETY: a known-folder id and an output pointer; the string is freed below.
    let result = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut path)
    };
    // SAFETY: on success a NUL-terminated string; on failure null, which yields nothing.
    let units = unsafe { from_wide_ptr(path) };
    // SAFETY: CoTaskMemFree accepts the returned pointer, null included.
    unsafe { CoTaskMemFree(path as *const c_void) };
    if result < 0 {
        return Err(PlatformError::io(
            "read a known folder",
            io::Error::from_raw_os_error(result),
        ));
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&units)))
}

struct WinPaths {
    home: PathBuf,
    dirs: AdeDirs,
    pipe: String,
    private_dir: Descriptor,
    private_file: Descriptor,
    user: Sid,
    default_owner: Sid,
}

fn absolute(what: &'static str, path: &Path) -> Result<(), PlatformError> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(PlatformError::InvalidInput {
            what,
            reason: format!("{} is not absolute", path.display()),
        })
    }
}

fn open(path: &Path, access: u32, flags: u32) -> io::Result<OwnedHandle> {
    let name = wide_path(path);
    // SAFETY: a NUL-terminated path; the result is checked.
    owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    })
}

fn flush(handle: HANDLE) -> io::Result<()> {
    // SAFETY: a file or directory handle with write access.
    check(unsafe { FlushFileBuffers(handle) })
}

/// A file system that cannot flush (some network redirectors) says so as `Unsupported`.
fn flush_error(error: io::Error, op: &'static str) -> PlatformError {
    if is_code(&error, ERROR_INVALID_FUNCTION) || is_code(&error, ERROR_NOT_SUPPORTED) {
        PlatformError::unsupported("FlushFileBuffers on this file system")
    } else {
        PlatformError::io(op, error)
    }
}

/// `sync_file` (4.8), which the fake platform shares.
pub(crate) fn flush_file(file: &File) -> Result<(), PlatformError> {
    let flushed = match flush(file.as_raw_handle()) {
        // FlushFileBuffers needs write access. A handle opened for reading is reopened for
        // writing on the same file; the flush covers the file, whichever handle asks.
        Err(error) if is_code(&error, ERROR_ACCESS_DENIED) => {
            // SAFETY: a valid file handle; the reopened handle is owned below.
            owned(unsafe {
                ReOpenFile(
                    file.as_raw_handle(),
                    GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    0,
                )
            })
            .and_then(|handle| flush(raw(&handle)))
        }
        result => result,
    };
    flushed.map_err(|error| flush_error(error, "flush a file"))
}

fn attributes(handle: HANDLE) -> io::Result<u32> {
    // SAFETY: an all-zero structure is a valid output buffer.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a handle with FILE_READ_ATTRIBUTES and the output structure.
    check(unsafe { GetFileInformationByHandle(handle, &mut info) })?;
    Ok(info.dwFileAttributes)
}

fn missing(error: &io::Error) -> bool {
    is_code(error, ERROR_FILE_NOT_FOUND) || is_code(error, ERROR_PATH_NOT_FOUND)
}

/// `\\?\` form of an absolute path, for the rename's target (4.5).
fn verbatim(path: &Path) -> Vec<u16> {
    let text = path.as_os_str();
    let units = super::win::units(text);
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    if units.starts_with(&prefix) {
        return units;
    }
    let unc: Vec<u16> = r"\\".encode_utf16().collect();
    if let Some(rest) = units.strip_prefix(unc.as_slice()) {
        let mut out: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        out.extend_from_slice(rest);
        return out;
    }
    let mut out = prefix;
    out.extend_from_slice(&units);
    out
}

impl WinPaths {
    fn refuse(dir: &Path, reason: &str) -> PlatformError {
        PlatformError::Conflict {
            what: "private directory",
            reason: format!("{} {reason}", dir.display()),
        }
    }
}

impl Paths for WinPaths {
    fn home(&self) -> &Path {
        &self.home
    }

    fn dirs(&self) -> &AdeDirs {
        &self.dirs
    }

    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        if self.pipe.chars().count() > PIPE_NAME_MAX {
            return Err(PlatformError::PathTooLong {
                len: self.pipe.chars().count(),
                max: PIPE_NAME_MAX,
            });
        }
        Ok(Rendezvous {
            runtime_dir: self.dirs.runtime.clone(),
            lock: self.dirs.runtime.join(names::LOCK_FILE),
            endpoint: EndpointAddress::NamedPipe(self.pipe.clone()),
        })
    }

    fn projects_root_default(&self) -> PathBuf {
        self.home.join("project")
    }

    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        absolute("private directory", dir)?;
        let mut absent = Vec::new();
        let mut probe = dir.to_path_buf();
        loop {
            match std::fs::symlink_metadata(&probe) {
                Ok(_) => break,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    absent.push(probe.clone());
                    if !probe.pop() {
                        break;
                    }
                }
                Err(error) => return Err(PlatformError::io("inspect a private directory", error)),
            }
        }
        let attributes_new = self.private_dir.attributes();
        for path in absent.iter().rev() {
            let name = wide_path(path);
            // SAFETY: a NUL-terminated path and a descriptor that outlives the call.
            if let Err(error) = check(unsafe { CreateDirectoryW(name.as_ptr(), &attributes_new) })
                && !is_code(&error, ERROR_ALREADY_EXISTS)
            {
                return Err(PlatformError::io("create a private directory", error));
            }
        }
        let handle = open(
            dir,
            READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )
        .map_err(|e| PlatformError::io("open a private directory", e))?;
        let found = attributes(raw(&handle))
            .map_err(|e| PlatformError::io("inspect a private directory", e))?;
        if found & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Self::refuse(dir, "is a link or junction"));
        }
        if found & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(Self::refuse(dir, "is not a directory"));
        }
        security::make_private(
            raw(&handle),
            &self.private_dir,
            &self.user,
            &self.default_owner,
        )
    }

    fn ensure_private_file(&self, file: &File) -> Result<(), PlatformError> {
        // SAFETY: a valid file handle; the reopened handle is owned below.
        let handle = owned(unsafe {
            ReOpenFile(
                file.as_raw_handle(),
                READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                0,
            )
        })
        .map_err(|e| PlatformError::io("reopen a private file", e))?;
        let found =
            attributes(raw(&handle)).map_err(|e| PlatformError::io("inspect a private file", e))?;
        if found & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(PlatformError::Conflict {
                what: "private file",
                reason: "not a regular file".into(),
            });
        }
        security::make_private(
            raw(&handle),
            &self.private_file,
            &self.user,
            &self.default_owner,
        )
    }

    fn empty_dir(&self) -> Result<PathBuf, PlatformError> {
        let dir = self.dirs.data.join("empty");
        self.ensure_private_dir(&dir)?;
        let mut entries = std::fs::read_dir(&dir)
            .map_err(|e| PlatformError::io("read the empty directory", e))?;
        if entries.next().is_some() {
            return Err(PlatformError::Conflict {
                what: "empty directory",
                reason: format!("{} is not empty", dir.display()),
            });
        }
        Ok(dir)
    }

    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError> {
        // `std::fs::canonicalize` is `GetFinalPathNameByHandleW` with `FILE_NAME_NORMALIZED |
        // VOLUME_NAME_DOS` on a `FILE_FLAG_BACKUP_SEMANTICS` handle (4.3).
        crate::fake::canonical_path(path)
    }

    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool {
        crate::portable::paths::is_within(root.as_str(), path.as_str(), PathStyle::Windows)
    }

    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError> {
        absolute("file id path", path)?;
        let handle = open(path, FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS).map_err(|e| {
            if missing(&e) {
                PlatformError::NotFound {
                    what: "file",
                    detail: path.display().to_string(),
                }
            } else {
                PlatformError::io("open for a file id", e)
            }
        })?;
        // SAFETY: an all-zero FILE_ID_INFO is a valid output buffer.
        let mut info: FILE_ID_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer and its size match the information class.
        check(unsafe {
            GetFileInformationByHandleEx(
                raw(&handle),
                FileIdInfo,
                &mut info as *mut FILE_ID_INFO as *mut c_void,
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        })
        .map_err(|e| PlatformError::io("read a file id", e))?;
        Ok(FileId::new(format!(
            "{:016x}:{:032x}",
            info.VolumeSerialNumber,
            u128::from_le_bytes(info.FileId.Identifier)
        )))
    }

    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError> {
        absolute("probed directory", dir)?;
        let name = format!(".ade-case-probe-{}", std::process::id());
        let probe = dir.join(&name);
        if std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
            .is_err()
        {
            return Ok(CaseSensitivity::Unknown);
        }
        let answer = if dir.join(name.to_uppercase()).exists() {
            CaseSensitivity::Insensitive
        } else {
            CaseSensitivity::Sensitive
        };
        let _ = std::fs::remove_file(&probe);
        Ok(answer)
    }

    fn check_slug(&self, name: &str) -> Result<(), NameProblem> {
        names::check_slug(name)
    }

    fn sync_file(&self, file: &File) -> Result<(), PlatformError> {
        flush_file(file)
    }

    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        absolute("rename source", from)?;
        absolute("rename target", to)?;
        let mut flags = FILE_FLAG_WRITE_THROUGH | FILE_FLAG_OPEN_REPARSE_POINT;
        // CreateFileW needs backup semantics for a directory, including a directory
        // reparse point. Inspect the entry itself and leave open to report lookup errors.
        if std::fs::symlink_metadata(from)
            .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0)
        {
            flags |= FILE_FLAG_BACKUP_SEMANTICS;
        }
        let handle = open(from, GENERIC_READ | GENERIC_WRITE | DELETE, flags).map_err(|e| {
            if missing(&e) {
                PlatformError::NotFound {
                    what: "rename source",
                    detail: from.display().to_string(),
                }
            } else {
                PlatformError::io("open the rename source", e)
            }
        })?;
        let mut file_system = [0u16; 32];
        // SAFETY: a valid handle and one output buffer of the length passed.
        check(unsafe {
            GetVolumeInformationByHandleW(
                raw(&handle),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                file_system.as_mut_ptr(),
                file_system.len() as u32,
            )
        })
        .map_err(|e| PlatformError::io("read the file system name", e))?;
        let len = file_system.iter().position(|&unit| unit == 0).unwrap_or(0);
        if String::from_utf16_lossy(&file_system[..len]) != "NTFS" {
            return Err(PlatformError::unsupported(
                "a durable rename outside NTFS (4.8)",
            ));
        }
        let target = verbatim(to);
        let header = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let size = header + (target.len() + 1) * 2;
        let mut buffer = vec![0u64; size.div_ceil(8)];
        // SAFETY: the buffer is 8-aligned, zeroed (ReplaceIfExists FALSE, no root directory) and
        // large enough for the header and the NUL-terminated name.
        unsafe {
            let info = buffer.as_mut_ptr() as *mut FILE_RENAME_INFO;
            (*info).FileNameLength = (target.len() * 2) as u32;
            let name = (info as *mut u8).add(header) as *mut u16;
            std::ptr::copy_nonoverlapping(target.as_ptr(), name, target.len());
        }
        // SAFETY: the handle has DELETE access; the structure is complete.
        check(unsafe {
            SetFileInformationByHandle(
                raw(&handle),
                FileRenameInfo,
                buffer.as_ptr() as *const c_void,
                size as u32,
            )
        })
        .map_err(|error| {
            if is_code(&error, ERROR_ALREADY_EXISTS) || is_code(&error, ERROR_FILE_EXISTS) {
                PlatformError::Conflict {
                    what: "rename target",
                    reason: format!("{} exists", to.display()),
                }
            } else {
                PlatformError::io("rename", error)
            }
        })?;
        // SAFETY: a valid handle opened for writing.
        check(unsafe { FlushFileBuffers(raw(&handle)) }).map_err(|e| PlatformError::NotDurable {
            path: to.to_path_buf(),
            detail: e.to_string(),
        })
    }

    /// 4.8: `FlushFileBuffers` on the directory itself, opened for writing with
    /// `FILE_FLAG_BACKUP_SEMANTICS`, which is how a directory handle is opened at all.
    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        absolute("directory to flush", dir)?;
        let handle = open(dir, GENERIC_WRITE, FILE_FLAG_BACKUP_SEMANTICS)
            .map_err(|e| PlatformError::io("open the directory to flush", e))?;
        flush(raw(&handle)).map_err(|error| flush_error(error, "flush a directory"))
    }

    fn long_paths(&self) -> LongPathSupport {
        let key = wide(r"SYSTEM\CurrentControlSet\Control\FileSystem".as_ref());
        let value_name = wide("LongPathsEnabled".as_ref());
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: NUL-terminated names and a DWORD output of the size passed.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value_name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                &mut value as *mut u32 as *mut c_void,
                &mut size,
            )
        };
        if status == 0 && value == 1 {
            LongPathSupport::Enabled
        } else {
            LongPathSupport::Disabled { limit: 260 }
        }
    }

    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        crate::portable::paths::bundled_exe(name)
    }
}
