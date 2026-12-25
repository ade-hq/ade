//! Editor selection and process launch shared by the three desktop platforms.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::{env, io};
use tokio::process::{Child, Command};

use super::{EditorOption, FilePlace};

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

/// How an editor is told the line of a file, by its own documentation (platform.md 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lines {
    /// `--goto file:line:column`
    Goto,
    /// `file:line:column`
    Suffix,
    /// `--line line --column column file`
    Options,
    /// The file opens at its start.
    Unknown,
}

pub(crate) struct Editor {
    label: String,
    pub(crate) program: PathBuf,
    pub(crate) before_folder: Vec<OsString>,
    after_folder: Vec<OsString>,
    lines: Lines,
}

impl Editor {
    pub(crate) fn new(label: &str, program: PathBuf) -> Self {
        Self {
            label: label.into(),
            program,
            before_folder: vec![],
            after_folder: vec![],
            lines: Lines::Unknown,
        }
    }

    pub(crate) fn taking(mut self, lines: Lines) -> Self {
        self.lines = lines;
        self
    }

    pub(crate) fn command(&self, folder: &Path) -> Command {
        self.command_with([folder.into()])
    }

    fn file_command(&self, file: &Path, place: Option<FilePlace>) -> Command {
        let with_place = |FilePlace { line, column }: FilePlace| {
            let mut name = file.as_os_str().to_owned();
            name.push(format!(":{line}"));
            if let Some(column) = column {
                name.push(format!(":{column}"));
            }
            name
        };
        let arguments = match (self.lines, place) {
            (Lines::Goto, Some(place)) => vec!["--goto".into(), with_place(place)],
            (Lines::Suffix, Some(place)) => vec![with_place(place)],
            (Lines::Options, Some(FilePlace { line, column })) => {
                let mut options: Vec<OsString> = vec!["--line".into(), line.to_string().into()];
                if let Some(column) = column {
                    options.extend(["--column".into(), column.to_string().into()]);
                }
                options.push(file.into());
                options
            }
            (Lines::Unknown, _) | (_, None) => vec![file.into()],
        };
        self.command_with(arguments)
    }

    fn command_with(&self, arguments: impl IntoIterator<Item = OsString>) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(&self.before_folder)
            .args(arguments)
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

pub(crate) fn lines_of(id: &str) -> Lines {
    match id {
        "code" | "codium" => Lines::Goto,
        "zed" => Lines::Suffix,
        // Gateway opens remote projects and documents no file argument.
        "gateway" => Lines::Unknown,
        // Kate and the JetBrains IDEs name the two options alike.
        _ => Lines::Options,
    }
}

/// A known editor behind a person's own command, such as `code --reuse-window`.
fn lines_of_program(program: &Path) -> Lines {
    let Some(stem) = program.file_stem().and_then(OsStr::to_str) else {
        return Lines::Unknown;
    };
    let stem = stem.to_ascii_lowercase();
    // The JetBrains IDEs on Windows: idea64.exe.
    let stem = stem.strip_suffix("64").unwrap_or(&stem);
    EDITORS
        .iter()
        .find(|(_, label, aliases)| aliases.contains(&stem) || label.eq_ignore_ascii_case(stem))
        .map_or(Lines::Unknown, |(id, _, _)| lines_of(id))
}

pub(crate) fn absolute_dirs(value: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    env::split_paths(value).filter(|path| path.is_absolute())
}

pub(crate) fn custom_editor(
    command: &str,
    executable: impl Fn(&OsStr) -> Option<PathBuf>,
    words: impl Fn(&str) -> Option<Vec<OsString>>,
) -> Option<Editor> {
    let custom = |program: PathBuf| {
        let lines = lines_of_program(&program);
        Editor::new("", program).taking(lines)
    };
    let trimmed = command.trim();
    if trimmed != command
        && Path::new(command).is_absolute()
        && let Some(program) = executable(OsStr::new(command))
    {
        return Some(custom(program));
    }
    if let Some(program) = executable(OsStr::new(trimmed)) {
        return Some(custom(program));
    }
    let mut args = words(trimmed)?.into_iter();
    let mut editor = custom(executable(&args.next()?)?);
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
    let discovery = Discovery::current();
    let known = discovery.editors();
    let installed = installed_editors(&discovery, &known);
    known
        .into_iter()
        .map(|(id, editor)| (id.to_owned(), editor))
        .chain(installed)
        .map(|(id, editor)| EditorOption {
            id,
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
        installed_editor(&discovery, id).or_else(|| find(discovery.editors(), id))
    };
    leave_running(editor.ok_or_else(unavailable)?.launch(folder)?);
    Ok(())
}

/// Start the chosen editor with a file, at its line when the editor takes one.
pub fn open_file(
    id: &str,
    command: Option<&str>,
    file: &Path,
    place: Option<FilePlace>,
) -> io::Result<()> {
    if !file.is_absolute() || !file.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the file is unavailable",
        ));
    }
    if id == "system" {
        // The system's opener runs a script or a program it is given, so it gets the folder.
        return open_editor(id, None, file.parent().unwrap_or(file));
    }
    let editor = file_editor(id, command).ok_or_else(unavailable)?;
    leave_running(editor.file_command(file, place).spawn()?);
    Ok(())
}

/// Whether the chosen editor opens a file at a line.
pub fn editor_takes_line(id: &str, command: Option<&str>) -> bool {
    file_editor(id, command).is_some_and(|editor| editor.lines != Lines::Unknown)
}

fn file_editor(id: &str, command: Option<&str>) -> Option<Editor> {
    let discovery = Discovery::current();
    if id == "other" {
        discovery.custom(command?)
    } else {
        installed_editor(&discovery, id).or_else(|| discovery.file_editor(id))
    }
}

pub(crate) fn find<K: AsRef<str>>(editors: Vec<(K, Editor)>, id: &str) -> Option<Editor> {
    editors
        .into_iter()
        .find_map(|(key, editor)| (key.as_ref() == id).then_some(editor))
}

const INSTALLED_PREFIX: &str = "installed:";

fn installed_editor(discovery: &Discovery, id: &str) -> Option<Editor> {
    if !id.starts_with(INSTALLED_PREFIX) {
        return None;
    }
    find(installed_editors(discovery, &discovery.editors()), id)
}

#[cfg(unix)]
fn installed_editors(discovery: &Discovery, known: &[(&str, Editor)]) -> Vec<(String, Editor)> {
    discovery.installed_editors(known)
}

#[cfg(windows)]
fn installed_editors(_discovery: &Discovery, _known: &[(&str, Editor)]) -> Vec<(String, Editor)> {
    vec![]
}

fn unavailable() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "editor is unavailable")
}

fn leave_running(mut child: Child) {
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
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

    /// The arguments an editor gets for a file at a line.
    pub(crate) fn file_arguments(editor: &Editor, file: &Path, place: FilePlace) -> Vec<OsString> {
        let command = editor.file_command(file, Some(place));
        command.as_std().get_args().map(Into::into).collect()
    }

    #[test]
    fn each_editor_gets_the_line_in_its_own_form() {
        let file = Path::new("/work/Мои заметки/app.ts");
        let place = |column| FilePlace { line: 42, column };
        for (id, with_column, line_only) in [
            (
                "code",
                vec!["--goto", "/work/Мои заметки/app.ts:42:7"],
                vec!["--goto", "/work/Мои заметки/app.ts:42"],
            ),
            (
                "zed",
                vec!["/work/Мои заметки/app.ts:42:7"],
                vec!["/work/Мои заметки/app.ts:42"],
            ),
            (
                "idea",
                vec!["--line", "42", "--column", "7", "/work/Мои заметки/app.ts"],
                vec!["--line", "42", "/work/Мои заметки/app.ts"],
            ),
            (
                "kate",
                vec!["--line", "42", "--column", "7", "/work/Мои заметки/app.ts"],
                vec!["--line", "42", "/work/Мои заметки/app.ts"],
            ),
            (
                "gateway",
                vec!["/work/Мои заметки/app.ts"],
                vec!["/work/Мои заметки/app.ts"],
            ),
        ] {
            let editor = Editor::new("", "editor".into()).taking(lines_of(id));
            assert_eq!(file_arguments(&editor, file, place(Some(7))), with_column);
            assert_eq!(file_arguments(&editor, file, place(None)), line_only);
            let plain = editor.file_command(file, None);
            assert_eq!(
                plain.as_std().get_args().collect::<Vec<_>>(),
                [file.as_os_str()]
            );
        }
    }

    #[test]
    fn a_known_editor_in_a_persons_own_command_gets_the_line() {
        for (program, lines) in [
            ("code", Lines::Goto),
            ("Code.exe", Lines::Goto),
            ("VSCodium.exe", Lines::Goto),
            ("zeditor", Lines::Suffix),
            ("idea.sh", Lines::Options),
            ("idea64.exe", Lines::Options),
            ("flatpak", Lines::Unknown),
            ("kitty", Lines::Unknown),
        ] {
            assert_eq!(lines_of_program(Path::new(program)), lines, "{program}");
        }
    }
}
