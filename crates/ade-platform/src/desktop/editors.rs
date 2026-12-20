//! Editor selection and process launch shared by the three desktop platforms.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::{env, io};
use tokio::process::{Child, Command};

use super::EditorOption;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
use crate::windows::editors::Discovery;
#[cfg(target_os = "linux")]
use linux::Discovery;
#[cfg(target_os = "macos")]
use macos::Discovery;

pub(crate) struct Editor {
    label: String,
    pub(crate) program: PathBuf,
    pub(crate) before_folder: Vec<OsString>,
    after_folder: Vec<OsString>,
}

impl Editor {
    pub(crate) fn new(label: &str, program: PathBuf) -> Self {
        Self {
            label: label.into(),
            program,
            before_folder: vec![],
            after_folder: vec![],
        }
    }

    pub(crate) fn command(&self, folder: &Path) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(&self.before_folder)
            .arg(folder)
            .args(&self.after_folder)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
    }

    fn launch(&self, folder: &Path) -> io::Result<Child> {
        if !folder.is_absolute() || !folder.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "editor folder is unavailable",
            ));
        }
        self.command(folder).spawn()
    }
}

// Stable editor IDs are also the values saved in the desktop preference.
pub(crate) const EDITORS: &[(&str, &str, &[&str])] = &[
    ("code", "Visual Studio Code", &["code"]),
    ("codium", "VSCodium", &["codium"]),
    ("zed", "Zed", &["zed", "zeditor"]),
    (
        "idea",
        "IntelliJ IDEA",
        &["idea", "idea.sh", "idea-community"],
    ),
    (
        "pycharm",
        "PyCharm",
        &["pycharm", "pycharm.sh", "pycharm-community"],
    ),
    ("webstorm", "WebStorm", &["webstorm", "webstorm.sh"]),
    ("clion", "CLion", &["clion", "clion.sh"]),
    ("goland", "GoLand", &["goland", "goland.sh"]),
    ("rustrover", "RustRover", &["rustrover", "rustrover.sh"]),
    ("rider", "Rider", &["rider", "rider.sh"]),
    ("phpstorm", "PhpStorm", &["phpstorm", "phpstorm.sh"]),
    ("rubymine", "RubyMine", &["rubymine", "rubymine.sh"]),
    ("datagrip", "DataGrip", &["datagrip", "datagrip.sh"]),
    ("dataspell", "DataSpell", &["dataspell", "dataspell.sh"]),
    ("aqua", "Aqua", &["aqua", "aqua.sh"]),
    ("gateway", "JetBrains Gateway", &["gateway", "gateway.sh"]),
    ("kate", "Kate", &["kate"]),
];

pub(crate) fn absolute_dirs(value: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    env::split_paths(value).filter(|path| path.is_absolute())
}

pub(crate) fn custom_editor(
    command: &str,
    executable: impl Fn(&OsStr) -> Option<PathBuf>,
    words: impl Fn(&str) -> Option<Vec<OsString>>,
) -> Option<Editor> {
    let command = command.trim();
    if let Some(program) = executable(OsStr::new(command)) {
        return Some(Editor::new("", program));
    }
    let mut args = words(command)?.into_iter();
    let mut editor = Editor::new("", executable(&args.next()?)?);
    editor.before_folder = args.collect();
    Some(editor)
}

#[cfg(unix)]
fn unix_executable(path_dirs: &[PathBuf], program: &OsStr) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return crate::is_runnable_file(path).then(|| path.to_owned());
    }
    if path.file_name()? != program {
        return None;
    }
    path_dirs
        .iter()
        .map(|dir| dir.join(program))
        .find(|path| crate::is_runnable_file(path))
}

#[cfg(unix)]
fn unix_custom(command: &str, executable: impl Fn(&OsStr) -> Option<PathBuf>) -> Option<Editor> {
    custom_editor(command, executable, |line| {
        exec_words(line).map(|words| words.into_iter().map(OsString::from).collect())
    })
}

#[cfg(unix)]
fn exec_words(value: &str) -> Option<Vec<String>> {
    let mut chars = value.chars();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_quotes = false;
    let mut started = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                started = true;
            }
            '\\' if in_quotes => {
                let escaped = chars.next()?;
                if !matches!(escaped, '"' | '\\' | '$' | '`') {
                    return None;
                }
                word.push(escaped);
            }
            ch if ch.is_ascii_whitespace() && !in_quotes => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            ch => {
                word.push(ch);
                started = true;
            }
        }
    }
    if in_quotes {
        return None;
    }
    if started {
        words.push(word);
    }
    Some(words)
}

/// List editors with a launcher on the current desktop.
pub fn editor_options() -> Vec<EditorOption> {
    Discovery::current()
        .editors()
        .into_iter()
        .map(|(id, editor)| EditorOption {
            id: id.into(),
            label: editor.label,
        })
        .collect()
}

/// Start the chosen editor with the folder passed as one argument.
pub fn open_editor(id: &str, command: Option<&str>, folder: &Path) -> io::Result<()> {
    let discovery = Discovery::current();
    let editor = if id == "other" {
        command.and_then(|command| discovery.custom(command))
    } else {
        discovery
            .editors()
            .into_iter()
            .find_map(|(key, editor)| (key == id).then_some(editor))
    }
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "editor is unavailable"))?;
    let mut child = editor.launch(folder)?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    pub(crate) struct Fixture(pub(crate) PathBuf);

    impl Fixture {
        pub(crate) fn new(name: &str) -> Self {
            let path = env::temp_dir().join(format!("ade-editor-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        pub(crate) fn dir(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir(&path).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
