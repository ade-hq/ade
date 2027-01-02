//! Windows editor discovery through PATH, App Paths, Uninstall and known install folders.
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::{env, fs, ptr};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW,
};
use windows_sys::Win32::UI::Shell::{
    CommandLineToArgvW, FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
    FOLDERID_UserProgramFiles, FOLDERID_Windows,
};

use super::paths::known_folder;
use super::win::{from_wide_ptr, wide};
use crate::desktop::editors::{
    EDITORS, Editor, INSTALLED_PREFIX, absolute_dirs, custom_editor, find, lines_of,
};
use crate::portable::win_search;

/// Windows records no editor category, so the editors beyond the known choices are named here:
/// the id that is saved, the label and the program. Each takes a folder or a file as it is.
const INSTALLED: &[(&str, &str, &str)] = &[
    ("android-studio", "Android Studio", "studio64.exe"),
    ("cursor", "Cursor", "Cursor.exe"),
    ("sublime-text", "Sublime Text", "sublime_text.exe"),
    ("visual-studio", "Visual Studio", "devenv.exe"),
    (
        "vscode-insiders",
        "Visual Studio Code - Insiders",
        "Code - Insiders.exe",
    ),
    ("windsurf", "Windsurf", "Windsurf.exe"),
];

/// The registry hives that list programs, each with its view for reading and for opening.
const HIVES: [(HKEY, u32, u32); 3] = [
    (HKEY_CURRENT_USER, 0, 0),
    (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6464KEY, KEY_WOW64_64KEY),
    (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6432KEY, KEY_WOW64_32KEY),
];

/// Where an Uninstall entry says its program is.
struct Uninstall {
    /// `DisplayIcon`
    icon: Option<PathBuf>,
    /// `InstallLocation`
    folder: Option<PathBuf>,
}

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
                &env::var("PATHEXT").unwrap_or_else(|_| win_search::DEFAULT_PATHEXT.into()),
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
                Some((id, Editor::new(label, program).taking(lines_of(id))))
            })
            .chain(
                self.explorer
                    .as_ref()
                    .filter(|path| native_executable(path))
                    .map(|path| ("system", Editor::new("File Explorer", path.clone()))),
            )
            .collect()
    }

    pub(crate) fn installed_editors(&self) -> Vec<(String, Editor)> {
        self.installed_editors_with(app_path, &uninstall_entries())
    }

    fn installed_editors_with(
        &self,
        registered: impl Fn(&str) -> Option<PathBuf>,
        uninstall: &[Uninstall],
    ) -> Vec<(String, Editor)> {
        INSTALLED
            .iter()
            .filter_map(|&(id, label, exe)| {
                let program = registered(exe)
                    .filter(|path| native_executable(path))
                    .or_else(|| uninstalled(uninstall, exe))?;
                Some((
                    format!("{INSTALLED_PREFIX}{id}"),
                    Editor::new(label, program),
                ))
            })
            .collect()
    }

    pub(crate) fn file_editor(&self, id: &str) -> Option<Editor> {
        find(self.editors(), id)
    }

    pub(crate) fn custom(&self, command: &str) -> Option<Editor> {
        custom_editor(command, |program| self.executable(program), windows_words)
    }

    fn executable(&self, program: &OsStr) -> Option<PathBuf> {
        win_search::matches(program, &self.path, &self.extensions)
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

/// An editor starts by its program, never through a command file.
fn native_extensions(pathext: &str) -> Vec<String> {
    let mut extensions = win_search::extensions(pathext);
    extensions.retain(|ext| matches!(ext.as_str(), "exe" | "com"));
    extensions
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
    HIVES.into_iter().find_map(|(hive, view, _)| {
        let path = read_path(hive, &key, None, view)?;
        native_executable(&path).then_some(path)
    })
}

/// The program of an Uninstall entry: its icon when that is the program, or one in its folder.
fn uninstalled(entries: &[Uninstall], exe: &str) -> Option<PathBuf> {
    entries.iter().find_map(|entry| {
        entry
            .icon
            .iter()
            .map(|icon| icon_file(icon))
            .filter(|file| {
                file.file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(exe))
            })
            .chain(
                entry
                    .folder
                    .iter()
                    .flat_map(|folder| [folder.join(exe), folder.join("bin").join(exe)]),
            )
            .find(|path| native_executable(path))
    })
}

/// `DisplayIcon` names a file, at times in quotes and with an icon number after a comma.
fn icon_file(icon: &Path) -> PathBuf {
    let Some(text) = icon.to_str() else {
        return icon.to_owned();
    };
    let file = match text.rsplit_once(',') {
        Some((file, number)) if number.trim().parse::<i32>().is_ok() => file,
        _ => text,
    };
    PathBuf::from(file.trim().trim_matches('"'))
}

/// The entries of the user's and the machine's Uninstall keys. It only reads the registry.
fn uninstall_entries() -> Vec<Uninstall> {
    let key = wide(OsStr::new(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
    ));
    let icon = wide(OsStr::new("DisplayIcon"));
    let folder = wide(OsStr::new("InstallLocation"));
    let mut entries = Vec::new();
    for (hive, view, access) in HIVES {
        let mut handle: HKEY = ptr::null_mut();
        // SAFETY: the key is NUL terminated and the handle is written only on success.
        let status =
            unsafe { RegOpenKeyExW(hive, key.as_ptr(), 0, KEY_READ | access, &mut handle) };
        if status != ERROR_SUCCESS {
            continue;
        }
        // A registry key name has at most 255 characters.
        let mut name = [0u16; 256];
        for index in 0.. {
            let mut length = name.len() as u32;
            // SAFETY: the handle is open, and length is the number of UTF-16 units the buffer
            // holds; the optional out parameters are null.
            let status = unsafe {
                RegEnumKeyExW(
                    handle,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            entries.push(Uninstall {
                icon: read_path(handle, &name, Some(&icon), view),
                folder: read_path(handle, &name, Some(&folder), view),
            });
        }
        // SAFETY: the handle came from a successful RegOpenKeyExW and is closed once.
        unsafe { RegCloseKey(handle) };
    }
    entries
}

/// A path value of a key: the default one when `name` is none.
fn read_path(hive: HKEY, key: &[u16], name: Option<&[u16]>, view: u32) -> Option<PathBuf> {
    // A REG_EXPAND_SZ value arrives expanded and passes as REG_SZ.
    let flags = RRF_RT_REG_SZ | view;
    // A Windows path is at most 32,767 UTF-16 code units, including its NUL.
    let mut value = vec![0u16; 32_767];
    let mut size = (value.len() * size_of::<u16>()) as u32;
    // SAFETY: the key and the name are NUL terminated and size is the writable byte count.
    let status = unsafe {
        RegGetValueW(
            hive,
            key.as_ptr(),
            name.map_or(ptr::null(), <[u16]>::as_ptr),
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

    #[test]
    fn an_additional_installed_editor_is_listed_once_and_its_saved_id_resolves_again() {
        let fixture = Fixture::new("windows-installed");
        let sublime_folder = fixture.dir("Sublime Text");
        let sublime = sublime_folder.join("sublime_text.exe");
        let studio_folder = fixture.dir("Android Studio");
        let studio = studio_folder.join("bin/studio64.exe");
        fs::create_dir(studio_folder.join("bin")).unwrap();
        let picked = fixture.dir("My Tools").join("My Editor.exe");
        for program in [&sublime, &studio, &picked] {
            fs::write(program, "").unwrap();
        }
        let discovery = Discovery {
            path: vec![],
            extensions: native_extensions(".EXE"),
            installations: vec![],
            explorer: None,
        };
        // Sublime Text is in App Paths and twice in Uninstall, Android Studio only in Uninstall.
        let registered = |name: &str| (name == "sublime_text.exe").then(|| sublime.clone());
        let uninstall = [
            Uninstall {
                icon: Some(format!(r#""{}",0"#, sublime.display()).into()),
                folder: None,
            },
            Uninstall {
                icon: None,
                folder: Some(sublime_folder),
            },
            Uninstall {
                icon: None,
                folder: Some(studio_folder),
            },
        ];
        let ids: Vec<_> = discovery
            .installed_editors_with(registered, &uninstall)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, ["installed:android-studio", "installed:sublime-text"]);

        // The saved id is found again, from either kind of Uninstall value alone.
        for entry in uninstall[..2].iter() {
            let editor = find(
                discovery.installed_editors_with(|_| None, std::slice::from_ref(entry)),
                "installed:sublime-text",
            )
            .unwrap();
            assert_eq!(editor.program, sublime);
        }
        let editor = find(
            discovery.installed_editors_with(|_| None, &uninstall),
            "installed:android-studio",
        )
        .unwrap();
        assert_eq!(editor.program, studio);

        // A program chosen by hand stays the one that was chosen.
        let manual = discovery.custom(picked.to_str().unwrap()).unwrap();
        assert_eq!(manual.program, picked);
    }

    #[test]
    fn reads_an_expandable_value_and_the_uninstall_keys_of_the_real_registry() {
        // Read only. Every Windows has this REG_EXPAND_SZ value, `%ProgramFiles%`.
        let key = wide(OsStr::new(r"Software\Microsoft\Windows\CurrentVersion"));
        let name = wide(OsStr::new("ProgramFilesPath"));
        let folder =
            read_path(HKEY_LOCAL_MACHINE, &key, Some(&name), RRF_SUBKEY_WOW6464KEY).unwrap();
        assert!(folder.is_dir(), "{folder:?}");
        assert!(!uninstall_entries().is_empty());
    }
}
