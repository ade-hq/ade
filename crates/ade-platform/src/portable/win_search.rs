//! Where Windows looks for a program by its name (contract 5.1): PATH, then the extensions PATHEXT
//! names. Editors and `Shells::resolve_program` share it. It has no `cfg`, so its tests run on Linux.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// PATHEXT of an environment that has none.
pub const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// What `CreateProcessW` or `cmd.exe` starts. PATHEXT also lists scripts such as `.JS`, which only
/// a file association opens.
const STARTS: [&str; 4] = ["exe", "com", "bat", "cmd"];

/// Whether a file with the extension `ext` starts, in any letter case.
pub fn starts(ext: &str) -> bool {
    STARTS.iter().any(|start| ext.eq_ignore_ascii_case(start))
}

/// The extensions of `pathext` that start, in lower case: `exe` and `com` first, because a command
/// file beside the program only leads to it.
pub fn extensions(pathext: &str) -> Vec<String> {
    let listed: Vec<String> = pathext
        .split(';')
        .filter_map(|item| item.trim().strip_prefix('.'))
        .map(str::to_ascii_lowercase)
        .filter(|ext| starts(ext))
        .collect();
    let mut found: Vec<String> = Vec::new();
    for ext in ["exe", "com"]
        .into_iter()
        .chain(listed.iter().map(String::as_str))
    {
        if listed.iter().any(|item| item == ext) && !found.iter().any(|item| item == ext) {
            found.push(ext.to_owned());
        }
    }
    found
}

/// The files `name` can mean, best first: a bare name in each folder of `dirs`, or an absolute
/// path as it is. A name with a folder in it that is not absolute means nothing.
pub fn matches<'a>(
    name: &'a OsStr,
    dirs: &'a [PathBuf],
    extensions: &'a [String],
) -> impl Iterator<Item = PathBuf> + 'a {
    let path = Path::new(name);
    let bare = path.file_name() == Some(name);
    path.is_absolute()
        .then(|| path.to_owned())
        .into_iter()
        .chain(
            dirs.iter()
                .filter(move |_| bare)
                .map(move |dir| dir.join(path)),
        )
        .flat_map(move |place| spellings(place, extensions))
        .filter(|file| file.is_file())
}

/// `place` itself when it names its extension, else `place` with each of `extensions`.
fn spellings(place: PathBuf, extensions: &[String]) -> Vec<PathBuf> {
    let named = place
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(starts);
    if named {
        return vec![place];
    }
    extensions
        .iter()
        .map(|ext| {
            // Added, not replaced: a name such as `python3.12` has a dot of its own.
            let mut file = place.as_os_str().to_owned();
            file.push(".");
            file.push(ext);
            PathBuf::from(file)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "ade-win-search-{}-{name} Пример",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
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

    fn all(name: impl AsRef<OsStr>, dirs: &[PathBuf], pathext: &str) -> Vec<PathBuf> {
        matches(name.as_ref(), dirs, &extensions(pathext)).collect()
    }

    #[test]
    fn a_program_comes_before_a_command_file_and_scripts_never_count() {
        assert_eq!(
            extensions(".CMD;.JS; .com;.EXE;.VBS;.BAT;.cmd;bad;"),
            ["exe", "com", "cmd", "bat"]
        );
        assert_eq!(extensions(DEFAULT_PATHEXT), ["exe", "com", "bat", "cmd"]);
        assert_eq!(extensions(".CMD"), ["cmd"]);
        assert!(extensions("").is_empty());
    }

    #[test]
    fn folders_go_in_paths_order_and_every_match_is_named() {
        let folder = Folder::new("order");
        let shim = folder.file("first/codex.cmd");
        // npm writes this file for Git Bash. Windows does not start it.
        folder.file("first/codex");
        let exe = folder.file("second/codex.exe");
        let beside = folder.file("second/codex.cmd");
        std::fs::create_dir_all(folder.0.join("third/codex.exe")).unwrap();
        let dirs = ["first", "second", "third", "missing"].map(|dir| folder.0.join(dir));
        assert_eq!(all("codex", &dirs, DEFAULT_PATHEXT), [shim, exe, beside]);
        assert!(all("claude", &dirs, DEFAULT_PATHEXT).is_empty());
    }

    #[test]
    fn a_name_can_bring_its_extension_a_dot_or_its_whole_path() {
        let folder = Folder::new("names");
        let shim = folder.file("codex.cmd");
        let dotted = folder.file("python3.12.exe");
        let dirs = [folder.0.clone()];
        assert_eq!(all("codex.cmd", &dirs, ".EXE"), std::slice::from_ref(&shim));
        assert!(all("codex.exe", &dirs, DEFAULT_PATHEXT).is_empty());
        assert_eq!(all("python3.12", &dirs, DEFAULT_PATHEXT), [dotted]);
        assert_eq!(
            all(&shim, &[], DEFAULT_PATHEXT),
            std::slice::from_ref(&shim)
        );
        assert_eq!(all(folder.0.join("codex"), &[], DEFAULT_PATHEXT), [shim]);
        for relative in ["./codex", "sub/codex", "..", ""] {
            assert!(
                all(relative, &dirs, DEFAULT_PATHEXT).is_empty(),
                "{relative}"
            );
        }
    }
}
