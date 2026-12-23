//! Where Windows keeps the shells that need not be on PATH (contract 5.2). It has no `cfg`, so its
//! tests run on Linux.

use std::path::{Path, PathBuf};

/// PowerShell 7 or later in the folders its installer makes, `<Program Files>\PowerShell\<major>`,
/// the highest one. A preview's folder has a name such as `7-preview` and is not taken.
pub fn powershell_in(program_files: &Path) -> Option<PathBuf> {
    let root = program_files.join("PowerShell");
    let mut majors: Vec<u32> = std::fs::read_dir(&root)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|major| *major >= 7)
        .collect();
    majors.sort_unstable();
    majors
        .into_iter()
        .rev()
        .map(|major| root.join(major.to_string()).join("pwsh.exe"))
        .find(|file| file.is_file())
}

/// Git Bash of the Git for Windows installed in `install`. MSYS2 has a `bash.exe` and a `git.exe`
/// too, but only Git for Windows has the folder `cmd`.
pub fn git_bash_in(install: &Path) -> Option<PathBuf> {
    let bash = install.join("bin").join("bash.exe");
    (install.is_absolute() && bash.is_file() && install.join("cmd").join("git.exe").is_file())
        .then_some(bash)
}

/// Git Bash of the install that `git`, a `git.exe` on PATH, belongs to. The installer puts
/// `<install>\cmd` on PATH; Git's own terminals also have `<install>\mingw64\bin`.
pub fn git_bash_of(git: &Path) -> Option<PathBuf> {
    git.ancestors().skip(2).take(2).find_map(git_bash_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "ade-win-shells-{}-{name} Пример",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            let mut path = self.0.clone();
            path.extend(name.split('/'));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_highest_released_powershell_that_is_there_is_taken() {
        let files = Folder::new("powershell");
        assert_eq!(powershell_in(&files.0), None);
        files.file("PowerShell/6/pwsh.exe");
        files.file("PowerShell/7-preview/pwsh.exe");
        assert_eq!(powershell_in(&files.0), None);
        let seven = files.file("PowerShell/7/pwsh.exe");
        // What an uninstall can leave.
        std::fs::create_dir_all(files.0.join("PowerShell/11")).unwrap();
        assert_eq!(powershell_in(&files.0), Some(seven));
        let ten = files.file("PowerShell/10/pwsh.exe");
        assert_eq!(powershell_in(&files.0), Some(ten));
    }

    #[test]
    fn git_bash_belongs_to_git_for_windows_alone() {
        let folder = Folder::new("git");
        let bash = folder.file("Git/bin/bash.exe");
        let install = folder.0.join("Git");
        assert_eq!(git_bash_in(&install), None);
        let git = folder.file("Git/cmd/git.exe");
        assert_eq!(git_bash_in(&install), Some(bash.clone()));
        assert_eq!(git_bash_in(Path::new("Git")), None);
        for git in [
            git,
            folder.file("Git/bin/git.exe"),
            folder.file("Git/mingw64/bin/git.exe"),
        ] {
            assert_eq!(git_bash_of(&git), Some(bash.clone()), "{}", git.display());
        }
        folder.file("msys64/usr/bin/bash.exe");
        assert_eq!(git_bash_of(&folder.file("msys64/usr/bin/git.exe")), None);
        assert_eq!(git_bash_of(&folder.file("shims/git.exe")), None);
    }
}
