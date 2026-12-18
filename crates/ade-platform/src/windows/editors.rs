//! Windows editor discovery through PATH, App Paths and known install folders.
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::{env, fs, ptr};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows_sys::Win32::UI::Shell::{
    CommandLineToArgvW, FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
    FOLDERID_UserProgramFiles, FOLDERID_Windows,
};

use super::paths::known_folder;
use super::win::{from_wide_ptr, wide};
use crate::desktop::editors::{EDITORS, Editor, absolute_dirs, custom_editor};

pub(crate) struct Discovery {
    path: Vec<PathBuf>,
    extensions: Vec<String>,
    installations: Vec<PathBuf>,
    explorer: Option<PathBuf>,
}

impl Discovery {
    pub(crate) fn current() -> Self {
        let user_programs = known_folder(&FOLDERID_UserProgramFiles)
            .ok()
            .into_iter()
            .flat_map(|path| [path.join("JetBrains"), path]);
        let user_jetbrains = known_folder(&FOLDERID_LocalAppData)
            .ok()
            .into_iter()
            .flat_map(|path| {
                [
                    path.join("JetBrains/Installations"),
                    path.join("JetBrains/Toolbox/apps"),
                ]
            });
        let machine = [&FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86]
            .into_iter()
            .filter_map(|id| known_folder(id).ok())
            .flat_map(|path| {
                [
                    path.join("JetBrains"),
                    path.join("JetBrains/Installations"),
                    path,
                ]
            });
        Self {
            path: env::var_os("PATH")
                .iter()
                .flat_map(|value| absolute_dirs(value))
                .collect(),
            extensions: native_extensions(
                &env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into()),
            ),
            installations: user_programs.chain(user_jetbrains).chain(machine).collect(),
            explorer: known_folder(&FOLDERID_Windows)
                .ok()
                .map(|dir| dir.join("explorer.exe")),
        }
    }

    pub(crate) fn editors(&self) -> Vec<(&'static str, Editor)> {
        self.editors_with(app_path)
    }

    fn editors_with(
        &self,
        registered: impl Fn(&str) -> Option<PathBuf>,
    ) -> Vec<(&'static str, Editor)> {
        let installs: Vec<_> = self
            .installations
            .iter()
            .flat_map(|root| {
                let mut entries: Vec<_> = fs::read_dir(root)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect();
                entries.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
                entries
            })
            .collect();
        EDITORS
            .iter()
            .filter_map(|&(id, label, _)| {
                let (name, exe) = install_names(id, label);
                let program = self
                    .executable(OsStr::new(id))
                    .or_else(|| self.executable(OsStr::new(exe)))
                    .or_else(|| self.executable_beside_shim(id, exe))
                    .or_else(|| registered(exe).filter(|path| native_executable(path)))
                    .or_else(|| installed(&installs, name, exe))?;
                Some((id, Editor::new(label, program)))
            })
            .chain(
                self.explorer
                    .as_ref()
                    .filter(|path| native_executable(path))
                    .map(|path| ("system", Editor::new("File Explorer", path.clone()))),
            )
            .collect()
    }

    pub(crate) fn custom(&self, command: &str) -> Option<Editor> {
        custom_editor(command, |program| self.executable(program), windows_words)
    }

    fn executable(&self, program: &OsStr) -> Option<PathBuf> {
        let path = Path::new(program);
        if path.is_absolute() {
            return self.with_extension(path);
        }
        if path.file_name()? != program {
            return None;
        }
        self.path
            .iter()
            .find_map(|root| self.with_extension(&root.join(path)))
    }

    fn with_extension(&self, path: &Path) -> Option<PathBuf> {
        if path.extension().is_some() {
            return native_executable(path).then(|| path.to_owned());
        }
        self.extensions
            .iter()
            .map(|ext| path.with_extension(ext))
            .find(|path| native_executable(path))
    }

    // VS Code and similar installers put a batch shim in bin/ beside the
    // install's real executable. Use the executable directly.
    fn executable_beside_shim(&self, id: &str, exe: &str) -> Option<PathBuf> {
        let shim = format!("{id}.cmd");
        self.path
            .iter()
            .filter(|dir| dir.ends_with("bin") && dir.join(&shim).is_file())
            .filter_map(|dir| dir.parent().map(|parent| parent.join(exe)))
            .find(|path| native_executable(path))
    }
}

fn native_extensions(pathext: &str) -> Vec<String> {
    // Prefer an .exe over any shim in the same PATH directory.
    ["exe", "com"]
        .into_iter()
        .filter(|ext| {
            pathext.split(';').any(|item| {
                item.trim()
                    .strip_prefix('.')
                    .is_some_and(|item| item.eq_ignore_ascii_case(ext))
            })
        })
        .map(str::to_owned)
        .collect()
}

fn native_executable(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com"))
        && path.is_file()
}

fn install_names<'a>(id: &str, label: &'a str) -> (&'a str, &'static str) {
    match id {
        "code" => ("Microsoft VS Code", "Code.exe"),
        "codium" => (label, "VSCodium.exe"),
        "zed" => (label, "zed.exe"),
        "idea" => (label, "idea64.exe"),
        "pycharm" => (label, "pycharm64.exe"),
        "webstorm" => (label, "webstorm64.exe"),
        "clion" => (label, "clion64.exe"),
        "goland" => (label, "goland64.exe"),
        "rustrover" => (label, "rustrover64.exe"),
        "rider" => (label, "rider64.exe"),
        "phpstorm" => (label, "phpstorm64.exe"),
        "rubymine" => (label, "rubymine64.exe"),
        "datagrip" => (label, "datagrip64.exe"),
        "dataspell" => (label, "dataspell64.exe"),
        "aqua" => (label, "aqua64.exe"),
        "gateway" => (label, "gateway64.exe"),
        "kate" => (label, "kate.exe"),
        _ => unreachable!("every editor has a Windows executable name"),
    }
}

fn installed(installations: &[PathBuf], name: &str, exe: &str) -> Option<PathBuf> {
    let prefix = format!("{} ", name.to_ascii_lowercase());
    installations
        .iter()
        .filter(|path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|entry| {
                    let entry = entry.to_ascii_lowercase();
                    let entry = entry.strip_prefix("jetbrains ").unwrap_or(&entry);
                    entry.eq_ignore_ascii_case(name) || entry.starts_with(&prefix)
                })
        })
        .flat_map(|path| [path.join(exe), path.join("bin").join(exe)])
        .find(|path| native_executable(path))
}

fn app_path(exe: &str) -> Option<PathBuf> {
    let key = wide(OsStr::new(&format!(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}"
    )));
    [
        (HKEY_CURRENT_USER, 0),
        (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6464KEY),
        (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6432KEY),
    ]
    .into_iter()
    .find_map(|(hive, view)| {
        let path = read_app_path(hive, &key, view)?;
        native_executable(&path).then_some(path)
    })
}

fn read_app_path(hive: HKEY, key: &[u16], view: u32) -> Option<PathBuf> {
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | view;
    // A Windows path is at most 32,767 UTF-16 code units, including its NUL.
    let mut value = vec![0u16; 32_767];
    let mut size = (value.len() * size_of::<u16>()) as u32;
    // SAFETY: the key is NUL terminated and size is the writable byte count.
    let status = unsafe {
        RegGetValueW(
            hive,
            key.as_ptr(),
            ptr::null(),
            flags,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = value.iter().position(|&unit| unit == 0)?;
    let units = &value[..len];
    let quote = b'"' as u16;
    let units = units
        .strip_prefix(&[quote])
        .and_then(|units| units.strip_suffix(&[quote]))
        .unwrap_or(units);
    Some(PathBuf::from(OsString::from_wide(units)))
}

fn windows_words(command: &str) -> Option<Vec<OsString>> {
    if command.is_empty() || command.contains('\0') {
        return None;
    }
    let line = wide(OsStr::new(command));
    let mut count = 0;
    // SAFETY: the command line is NUL terminated and count is writable.
    let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut count) };
    if argv.is_null() {
        return None;
    }
    // SAFETY: the API returned count string pointers and each is NUL terminated.
    let args = unsafe {
        std::slice::from_raw_parts(argv, count as usize)
            .iter()
            .map(|&arg| OsString::from_wide(&from_wide_ptr(arg)))
            .collect()
    };
    // SAFETY: all strings have been copied. This frees the allocation that owns them.
    unsafe { LocalFree(argv.cast()) };
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::editors::tests::Fixture;

    #[test]
    fn detects_native_executables_in_path_install_folders_and_app_paths() {
        let fixture = Fixture::new("windows-discovery");
        let bin = fixture.dir("path");
        let code = fixture.dir("Microsoft VS Code");
        let code_bin = code.join("bin");
        let programs = fixture.dir("Programs");
        let idea = programs.join("JetBrains IntelliJ IDEA 2026.3/bin");
        fs::create_dir(&code_bin).unwrap();
        fs::create_dir_all(&idea).unwrap();
        fs::write(bin.join("codium.cmd"), "").unwrap();
        fs::write(bin.join("codium.exe"), "").unwrap();
        fs::write(code_bin.join("code.cmd"), "").unwrap();
        fs::write(code.join("Code.exe"), "").unwrap();
        fs::write(idea.join("idea64.exe"), "").unwrap();
        let zed = fixture.0.join("Custom Zed.exe");
        fs::write(&zed, "").unwrap();
        let discovery = Discovery {
            path: vec![bin.clone(), code_bin.clone()],
            extensions: native_extensions(".CMD;.EXE;.COM;.BAT"),
            installations: vec![programs],
            explorer: None,
        };
        let editors: std::collections::BTreeMap<_, _> = discovery
            .editors_with(|name| (name == "zed.exe").then(|| zed.clone()))
            .into_iter()
            .collect();
        assert_eq!(
            editors.keys().copied().collect::<Vec<_>>(),
            ["code", "codium", "idea", "zed"]
        );
        assert_eq!(editors["code"].program, code.join("Code.exe"));
        assert_eq!(editors["codium"].program, bin.join("codium.exe"));
        assert_eq!(editors["idea"].program, idea.join("idea64.exe"));
        assert_eq!(editors["zed"].program, zed);
        assert!(
            discovery
                .custom(code_bin.join("code.cmd").to_str().unwrap())
                .is_none()
        );
    }

    #[tokio::test]
    async fn passes_windows_quoted_arguments_and_one_literal_folder_to_the_editor() {
        // Reuse the native test binary as a recording editor. --skip accepts
        // the folder as its value, so the recorder still runs in the child.
        const RECORD: &str = "ADE_WINDOWS_EDITOR_ARGV_TEST";
        if let Some(record) = env::var_os(RECORD) {
            let argv: Vec<_> = env::args().skip(1).collect();
            fs::write(record, serde_json::to_vec(&argv).unwrap()).unwrap();
            return;
        }
        let fixture = Fixture::new("windows-argv");
        let original = env::current_exe().unwrap();
        let executable = fixture.0.join("Test Editor.exe");
        fs::copy(original, &executable).unwrap();
        let folder = fixture.dir("work tree $HOME & [draft]");
        let record = fixture.0.join("args.json");
        let test = "windows::editors::tests::passes_windows_quoted_arguments_and_one_literal_folder_to_the_editor";
        let custom = format!(r#""{}" --exact {test} --skip"#, executable.display());
        let discovery = Discovery {
            path: vec![],
            extensions: vec![],
            installations: vec![],
            explorer: None,
        };
        let editor = discovery.custom(&custom).unwrap();
        let status = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            editor
                .command(&folder)
                .env(RECORD, &record)
                .kill_on_drop(true)
                .status(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(status.success());
        let output: Vec<String> = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
        assert_eq!(
            output,
            ["--exact", test, "--skip", folder.to_str().unwrap()]
        );
        let args =
            windows_words(r#"editor.exe --config "C:\Program Files\Editor\config.json""#).unwrap();
        assert_eq!(
            args,
            [
                "editor.exe",
                "--config",
                r"C:\Program Files\Editor\config.json"
            ]
        );
    }
}
